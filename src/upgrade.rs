//! Upgrade reports reuse the ordinary check, including suppression and notebook fix guards.
//! A variant's diagnostic interval and its replacement's minimum version are independent.
use std::collections::BTreeMap;
use std::fmt::Write as _;

use anyhow::{Context, Result, bail};
use pep440_rs::Version;
use pep508_rs::PackageName;
use ruff_diagnostics::Applicability;
use serde::Serialize;

use crate::CheckSummary;
use crate::diagnostic::{Diagnostic, OutputFormat, json_items};
use crate::notebook::report_location;
use crate::registry::{Pack, RuleMeta, Severity};
use crate::versions::{LibraryVersions, normalize_distribution_name};

#[derive(Debug, Clone, Default)]
pub struct Targets(BTreeMap<PackageName, Target>);

#[derive(Debug, Clone)]
struct Target {
    version: Version,
    has_versioned_rules: bool,
}

// Includes packs whose bounds are only set at individual match sites. All
// replacement distributions currently correspond to registered packs too.
fn has_versioned_rules(pack: Pack) -> bool {
    if pack == Pack::Polars {
        return cfg!(feature = "typed");
    }
    matches!(
        pack,
        Pack::Arch
            | Pack::CategoryEncoders
            | Pack::Cvxpy
            | Pack::Dspy
            | Pack::Linearmodels
            | Pack::Mapie
            | Pack::Numpy
            | Pack::Optuna
            | Pack::Pandas
            | Pack::Pymc
            | Pack::Pymoo
            | Pack::Scipy
            | Pack::Skfolio
            | Pack::Sklearn
            | Pack::Sklego
            | Pack::Statsmodels
            | Pack::Xgboost
    )
}

impl Targets {
    pub fn parse(raw: &[String]) -> Result<Self> {
        let mut targets = BTreeMap::new();
        for arg in raw {
            let Some((name, version)) = arg.split_once('=') else {
                bail!("invalid --target `{arg}`, expected <pkg>=<version>");
            };
            // pep508_rs accepts the empty string as a PackageName.
            if name.is_empty() {
                bail!("invalid package name in --target `{arg}`");
            }
            let name = normalize_distribution_name(name)
                .with_context(|| format!("invalid package name in --target `{arg}`"))?;
            if name.as_ref() == "python" {
                bail!("use --python-version to set the Python version instead of --target");
            }
            let Some(&pack) = Pack::ALL.iter().find(|pack| {
                let meta = pack.meta();
                !meta.import_roots.is_empty()
                    && !meta.opt_in
                    && normalize_distribution_name(pack.as_str()).is_ok_and(|dist| dist == name)
            }) else {
                bail!("unknown --target package `{name}`");
            };
            let version = version
                .parse::<Version>()
                .with_context(|| format!("invalid version in --target `{arg}`"))?;
            match targets.entry(name) {
                std::collections::btree_map::Entry::Occupied(entry) => {
                    bail!("duplicate --target for `{}`", entry.key());
                }
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(Target {
                        version,
                        has_versioned_rules: has_versioned_rules(pack),
                    });
                }
            }
        }
        Ok(Self(targets))
    }

    pub(crate) fn get(&self, name: &str) -> Option<&Version> {
        if self.0.is_empty() {
            return None;
        }
        self.0
            .get(&normalize_distribution_name(name).ok()?)
            .map(|t| &t.version)
    }

    /// Select the old advice only for an explicitly requested older release.
    pub(crate) fn before(&self, name: &str, boundary: &'static str) -> bool {
        self.get(name)
            .is_some_and(|target| target < &version(boundary))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Bounds {
    pub since: Option<&'static str>,
    pub until: Option<&'static str>,
}

fn version(raw: &'static str) -> Version {
    raw.parse()
        .expect("static rule bounds must be PEP 440 versions")
}

impl Bounds {
    pub fn contains(self, target: &Version) -> bool {
        self.since.is_none_or(|v| target >= &version(v))
            && self.until.is_none_or(|v| target < &version(v))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Variant {
    pub(crate) rule: &'static RuleMeta,
    bounds: Option<Bounds>,
    replacement: Option<Replacement>,
}

#[derive(Clone, Copy, Debug)]
struct Replacement {
    package: &'static str,
    minimum: &'static [u64],
}

impl From<&'static RuleMeta> for Variant {
    fn from(rule: &'static RuleMeta) -> Self {
        Self {
            rule,
            bounds: None,
            replacement: None,
        }
    }
}

impl RuleMeta {
    pub fn since(&'static self, since: &'static str) -> Variant {
        self.bounded(Some(since), None)
    }

    pub fn bounded(
        &'static self,
        since: Option<&'static str>,
        until: Option<&'static str>,
    ) -> Variant {
        Variant {
            bounds: (since.is_some() || until.is_some()).then_some(Bounds { since, until }),
            ..self.into()
        }
    }
}

impl Variant {
    /// Apply the replacement gate only to otherwise safe edits. Unsafe edits (e.g. ambiguous
    /// receivers, positional collisions, or unpacking) can never be promoted by a target.
    #[must_use]
    pub fn replacement(self, minimum: &'static [u64]) -> Self {
        self.replacement_in(self.rule.pack.as_str(), minimum)
    }

    #[must_use]
    pub fn optional_replacement(self, minimum: Option<&'static [u64]>) -> Self {
        minimum.map_or(self, |floor| self.replacement(floor))
    }

    #[must_use]
    pub fn replacement_in(mut self, package: &'static str, minimum: &'static [u64]) -> Self {
        self.replacement = Some(Replacement { package, minimum });
        self
    }

    pub(crate) fn active_at(self, target: &Version) -> bool {
        self.bounds
            .or_else(|| rule_bounds(self.rule.id))
            .is_some_and(|b| b.contains(target))
    }

    pub(crate) fn evaluate(
        self,
        d: &mut Diagnostic,
        declared: &LibraryVersions,
        targets: &Targets,
    ) {
        let eligible = self.replacement.filter(|_| {
            d.fix
                .as_ref()
                .is_some_and(|fix| fix.applicability() == Applicability::Safe)
        });
        let mut unlock = false;
        if let Some(replacement) = eligible {
            let minimum = Version::new(replacement.minimum);
            let package = replacement.package;
            let already_safe = declared.floor_satisfies(package, &minimum) == Some(true);
            let safe = targets.get(package).map_or(already_safe, |v| v >= &minimum);
            if !safe {
                d.fix = d
                    .fix
                    .take()
                    .map(|f| f.with_applicability(Applicability::Unsafe));
            } else if !already_safe {
                unlock = true;
            }
        }
        if targets.is_empty() {
            return;
        }
        let bounds = self.bounds.or_else(|| rule_bounds(self.rule.id));
        let library = self.rule.pack.as_str();
        let target = targets.get(library);
        let baseline = declared.floor(library);
        // An early replacement can unlock before a deprecation starts. Expired
        // advice, including any associated edit, must never be selected.
        if let Some(end) = bounds.and_then(|b| b.until)
            && target.or(baseline).is_some_and(|v| v >= &version(end))
        {
            return;
        }
        let active = bounds.zip(target).is_some_and(|(b, v)| b.contains(v));
        if active || unlock || (target.is_some() && bounds.is_none()) {
            d.impact = Some(Box::new(Impact {
                bounds,
                active_at_declared_floor: bounds.zip(baseline).map(|(b, v)| b.contains(v)),
                bucket: active.then(|| Bucket::classify(d)),
                replacement: eligible,
                unlock,
            }));
        }
    }
}

// Uniform intervals and defaults for families whose exceptions are tagged at the match site.
// Mixed families with unbounded cases have no default. Keep unrelated checks out of the report.
const RULE_BOUNDS: &[(&str, &str)] = &[
    ("arch/arch-unseeded-draws", "5.0"),
    ("arch/opt-bandwidth-as-bandwidth", "9.0"),
    ("arch/reindex-is-default", "6.2"),
    ("arch/removed-in-arch", "8.0"),
    ("category_encoders/cols-left-to-dtype", "2.10"),
    ("category_encoders/removed-in-category-encoders", "2.0"),
    ("cvxpy/star-matmul", "1.1"),
    ("dspy/deprecated-react-v2", "3.5"),
    ("dspy/deprecated-two-step-adapter", "3.5"),
    ("linearmodels/kernel-default-bandwidth", "7.1"),
    ("mapie/removed-in-mapie", "1.0"),
    ("numpy/log-of-det", "2.0"),
    ("numpy/unpackbits-popcount", "2.0"),
    ("numpy/vecdot", "2.0"),
    ("optuna/deprecated-suggest-api", "3.0"),
    ("pandas/chained-assignment", "2.2"),
    ("pandas/concat-then-category", "3.1"),
    ("pandas/datetime-unit-check", "3.0"),
    ("pandas/day-frequency-with-time-zone", "3.0"),
    ("pandas/deprecated-in-pandas-3", "3.0"),
    ("pandas/epoch-from-int-cast", "3.0"),
    ("pandas/filter-items", "3.1"),
    ("pandas/groupby-apply-reads-key", "2.2"),
    ("pandas/inplace-on-column", "2.2"),
    ("pandas/merge-indicator-anti-join", "3.0"),
    ("pandas/mixed-offsets-without-utc", "2.1"),
    ("pandas/object-dtype-check", "3.0"),
    ("pandas/positional-key-on-labels", "2.1"),
    ("pandas/reduction-level-argument", "1.3"),
    ("pandas/stack-dropna", "3.0"),
    ("pandas/str-replace-regex-default", "2.0"),
    ("pandas/write-through-values", "3.0"),
    ("pymc/deprecated-nuts-sampler-kwargs", "6.0"),
    ("pymc/deprecated-return-inferencedata-false", "6.0"),
    ("pymc/removed-data-container", "6.0"),
    ("pymc/removed-sd-parameter", "5.0"),
    ("pymoo/algorithm-read-after-minimize", "0.6"),
    ("pymoo/constraint-not-declared", "0.6"),
    ("pymoo/elementwise-runner", "0.6"),
    ("pymoo/evaluate-returns-value", "0.6"),
    ("pymoo/has-terminated-assignment", "0.6"),
    ("pymoo/hv-reference-point", "0.6"),
    ("pymoo/ignored-problem-keyword", "0.6"),
    ("pymoo/indicator-normalize-ignored", "0.6"),
    ("pymoo/moead-arguments", "0.5"),
    ("pymoo/mutation-prob-per-individual", "0.6"),
    ("pymoo/n-constr-keyword", "0.6"),
    ("pymoo/numpy-seed-ignored", "0.6.1.6"),
    ("pymoo/objectives-stacked-by-row", "0.6"),
    ("pymoo/positional-problem-bounds", "0.6"),
    ("pymoo/reused-algorithm-without-copy", "0.6"),
    ("pymoo/setup-positional-termination", "0.6"),
    ("scipy/ckdtree", "1.6"),
    ("scipy/rng-keyword", "1.15"),
    ("skfolio/removed-in-skfolio", "1.0"),
    ("skfolio/skfolio-base-hierarchical-check", "1.14.4"),
    ("skfolio/skfolio-cost-periodicity", "1.14.4"),
    ("skfolio/skfolio-cpcv-zero-purge", "1.14.4"),
    ("skfolio/skfolio-estimator-on-optimizer", "1.14.4"),
    ("skfolio/skfolio-factor-model-class", "1.14.4"),
    ("skfolio/skfolio-grid-search-vs-online", "1.14.4"),
    ("skfolio/skfolio-invalid-convex-bounds", "1.14.4"),
    ("skfolio/skfolio-log-returns-in-optimizer", "1.14.4"),
    ("skfolio/skfolio-metadata-routing-setup", "1.14.4"),
    ("skfolio/skfolio-missing-fallback-in-cv", "1.14.4"),
    ("skfolio/skfolio-panel-inactive-policy", "1.14.4"),
    ("skfolio/skfolio-preselection-before-split", "1.14.4"),
    ("skfolio/skfolio-prices-not-returns", "1.14.4"),
    ("skfolio/skfolio-shuffled-returns-split", "1.14.4"),
    ("skfolio/skfolio-sklearn-cross-val-predict", "1.14.4"),
    ("skfolio/skfolio-string-enum-option", "1.14.4"),
    ("skfolio/skfolio-unchecked-failed-portfolio", "1.14.4"),
    ("skfolio/skfolio-unseeded-estimator", "1.14.4"),
    ("skfolio/skfolio-weight-drift-uncompounded", "1.14.4"),
    ("sklearn/column-transformer-removed", "1.7"),
    ("sklego/removed-in-sklego", "0.8"),
    ("statsmodels/deprecated-var-seed", "0.15"),
    ("statsmodels/removed-tsa-arguments", "0.15"),
    ("xgboost/removed-gpu-hist", "3.1.0"),
];

fn rule_bounds(id: &str) -> Option<Bounds> {
    let index = RULE_BOUNDS
        .binary_search_by_key(&id, |(rule, _)| *rule)
        .ok()?;
    Some(Bounds {
        since: Some(RULE_BOUNDS[index].1),
        until: None,
    })
}

#[derive(Debug, Clone)]
pub(crate) struct Impact {
    bounds: Option<Bounds>,
    bucket: Option<Bucket>,
    active_at_declared_floor: Option<bool>,
    replacement: Option<Replacement>,
    unlock: bool,
}

#[derive(Serialize)]
struct Group<'a, T> {
    library: &'a str,
    target_version: &'a Version,
    has_versioned_rules: bool,
    unversioned_findings: Vec<T>,
    breaking: Vec<T>,
    cleanup: Vec<T>,
    unlocked_fixes: Vec<T>,
}

#[derive(Clone, Copy, Debug)]
enum Bucket {
    Breaking,
    Cleanup,
}

const CLEANUP_RULES: &[&str] = &[
    "arch/arch-unseeded-draws",
    "arch/reindex-is-default",
    "category_encoders/cols-left-to-dtype",
    "numpy/char-module",
    "numpy/log-of-det",
    "numpy/unpackbits-popcount",
    "numpy/vecdot",
    "pandas/concat-then-category",
    "pandas/filter-items",
    "pandas/merge-indicator-anti-join",
    "pandas/sort-then-reset-index",
    "pymoo/hv-reference-point",
    "scipy/ckdtree",
    "scipy/legacy-interpolate",
    "scipy/legacy-signal",
    "scipy/log-of-special",
    "scipy/rng-keyword",
    "scipy/sparse-matrix-api",
    "scipy/special-complement",
    "skfolio/skfolio-cost-periodicity",
    "skfolio/skfolio-cpcv-zero-purge",
    "skfolio/skfolio-unseeded-estimator",
];

impl Bucket {
    fn classify(d: &Diagnostic) -> Self {
        match d.severity {
            Severity::Error => Self::Breaking,
            Severity::Info | Severity::Hint => Self::Cleanup,
            Severity::Warning if CLEANUP_RULES.contains(&d.rule.id) => Self::Cleanup,
            Severity::Warning => Self::Breaking,
        }
    }
}

impl Targets {
    // Run after notebook filtering, which can discard an otherwise valid fix.
    fn retain_findings(summary: &mut CheckSummary) {
        summary.diagnostics.retain_mut(|d| {
            let Some(impact) = &mut d.impact else {
                return false;
            };
            if d.fix.is_none() {
                impact.unlock = false;
                impact.replacement = None;
            }
            impact.bucket.is_some() || impact.unlock || impact.bounds.is_none()
        });
    }

    fn groups<'a, T>(
        &'a self,
        summary: &'a CheckSummary,
        item: impl Fn(usize, &'a Diagnostic, &'a Impact) -> T,
    ) -> Vec<Group<'a, T>> {
        let mut groups: BTreeMap<_, _> = self
            .0
            .iter()
            .map(|(name, target)| {
                (
                    name,
                    Group {
                        library: name.as_ref(),
                        target_version: &target.version,
                        has_versioned_rules: target.has_versioned_rules,
                        unversioned_findings: Vec::new(),
                        breaking: Vec::new(),
                        cleanup: Vec::new(),
                        unlocked_fixes: Vec::new(),
                    },
                )
            })
            .collect();
        for (i, d) in summary.diagnostics.iter().enumerate() {
            let Some(impact) = &d.impact else {
                continue;
            };
            if let Ok(name) = normalize_distribution_name(d.rule.pack.as_str())
                && let Some(group) = groups.get_mut(&name)
            {
                match impact.bucket {
                    Some(Bucket::Breaking) => group.breaking.push(item(i, d, impact)),
                    Some(Bucket::Cleanup) => group.cleanup.push(item(i, d, impact)),
                    None if impact.bounds.is_none() => {
                        group.unversioned_findings.push(item(i, d, impact));
                    }
                    None => {}
                }
            }
            if impact.unlock
                && let Some(replacement) = impact.replacement
                && let Ok(name) = normalize_distribution_name(replacement.package)
                && let Some(group) = groups.get_mut(&name)
            {
                group.unlocked_fixes.push(item(i, d, impact));
            }
        }
        groups.into_values().collect()
    }

    pub fn render(&self, summary: &mut CheckSummary, format: OutputFormat) -> Result<String> {
        Self::retain_findings(summary);
        let report = if format == OutputFormat::Json {
            self.json(summary)?
        } else {
            self.terminal(summary)?
        };
        // Undated findings and unlock-only edits belong in the report, but the CLI footer and exit
        // policy count only diagnostics active at the requested version.
        summary.diagnostics.retain(|d| {
            d.impact
                .as_ref()
                .is_some_and(|impact| impact.bucket.is_some())
        });
        Ok(report)
    }

    fn terminal(&self, summary: &CheckSummary) -> Result<String> {
        let mut out = String::new();
        for group in self.groups(summary, |_, d, impact| (d, impact)) {
            writeln!(out, "{}={}", group.library, group.target_version)?;
            if !group.has_versioned_rules {
                writeln!(out, "  No version-bounded rules for this package.")?;
            }
            for (heading, findings, show_status) in [
                ("Will break / deprecated at target", group.breaking, true),
                (
                    "Newly redundant / cleanup opportunities",
                    group.cleanup,
                    true,
                ),
                ("Newly unlockable safe fixes", group.unlocked_fixes, false),
            ]
            .into_iter()
            .chain((!group.unversioned_findings.is_empty()).then_some((
                "Findings without version metadata",
                group.unversioned_findings,
                false,
            ))) {
                writeln!(out, "  {heading} ({})", findings.len())?;
                for (d, impact) in findings {
                    write!(
                        out,
                        "    {}:{} [{}] {}",
                        d.path.display(),
                        report_location(&summary.notebooks, &d.path, d.location),
                        d.rule.id,
                        d.message
                    )?;
                    if show_status && impact.active_at_declared_floor == Some(true) {
                        out.push_str(" (already flagged at the declared minimum)");
                    }
                    if show_status
                        && let Some(replacement) = impact.replacement
                        && d.fix
                            .as_ref()
                            .is_some_and(|fix| fix.applicability() == Applicability::Unsafe)
                    {
                        write!(
                            out,
                            " (safe fix requires {}>={})",
                            normalize_distribution_name(replacement.package)?,
                            Version::new(replacement.minimum)
                        )?;
                    }
                    out.push('\n');
                }
            }
        }
        Ok(out)
    }

    fn json(&self, summary: &CheckSummary) -> Result<String> {
        use crate::diagnostic::JsonItem;
        #[derive(Serialize)]
        struct Finding<'a> {
            #[serde(flatten)]
            diagnostic: &'a JsonItem<'a>,
            #[serde(flatten)]
            bounds: Bounds,
            #[serde(skip_serializing_if = "Option::is_none")]
            replacement_package: Option<PackageName>,
            #[serde(skip_serializing_if = "Option::is_none")]
            replacement_minimum: Option<Version>,
            active_at_declared_floor: Option<bool>,
        }
        #[derive(Serialize)]
        struct Report<'a> {
            targets: Vec<Group<'a, Finding<'a>>>,
            errors: &'a [JsonItem<'a>],
        }
        let (items, first_diagnostic) = json_items(summary);
        let (errors, diagnostics) = items.split_at(first_diagnostic);
        let targets = self.groups(summary, |i, _, impact| Finding {
            diagnostic: &diagnostics[i],
            bounds: impact.bounds.unwrap_or_default(),
            active_at_declared_floor: impact.active_at_declared_floor,
            replacement_package: impact.replacement.map(|r| {
                normalize_distribution_name(r.package)
                    .expect("replacement distributions must be valid package names")
            }),
            replacement_minimum: impact.replacement.map(|r| Version::new(r.minimum)),
        });
        let mut out = serde_json::to_string_pretty(&Report { targets, errors })?;
        out.push('\n');
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::all_rules;
    use ruff_diagnostics::{Edit, Fix};
    use ruff_source_file::LineColumn;
    use ruff_text_size::TextRange;
    use std::path::Path;

    #[test]
    fn intervals_are_half_open_in_pep440_order() {
        let bounds = Bounds {
            since: Some("2.0"),
            until: Some("3.0"),
        };
        assert!(!bounds.contains(&version("2rc1")));
        assert!(bounds.contains(&version("2")));
        assert!(bounds.contains(&version("3.0.dev1")));
        assert!(!bounds.contains(&version("3.0.0")));
        assert!(!bounds.contains(&version("3.0+local")));
        assert!(
            Bounds {
                since: None,
                ..bounds
            }
            .contains(&version("1.0"))
        );
        assert!(
            Bounds {
                until: None,
                ..bounds
            }
            .contains(&version("1!1.0"))
        );
    }

    #[test]
    fn expiry_excludes_even_a_newly_safe_replacement() {
        let rule = all_rules()
            .iter()
            .copied()
            .find(|r| r.id == "pandas/lambda-in-assign")
            .expect("registered rule");
        let variant = rule.bounded(Some("2"), Some("3")).replacement(&[2, 5]);
        for (target, active, unlocked) in [
            ("pandas=1", false, false),
            ("pandas=2", true, false),
            ("pandas=2.5", true, true),
            ("pandas=3", false, false),
            ("pandas=4", false, false),
        ] {
            let targets = Targets::parse(&[target.into()]).expect("valid target");
            let mut d = Diagnostic::new(
                rule,
                Path::new("x.py"),
                TextRange::default(),
                LineColumn::default(),
                "arbitrary message",
            );
            d.fix = Some(Fix::safe_edit(Edit::range_deletion(TextRange::default())));
            variant.evaluate(&mut d, &LibraryVersions::default(), &targets);
            assert_eq!(
                d.impact
                    .as_ref()
                    .is_some_and(|impact| impact.bucket.is_some()),
                active
            );
            assert_eq!(
                d.impact.as_ref().is_some_and(|impact| impact.unlock),
                unlocked
            );
        }
    }

    #[test]
    fn static_metadata_references_registered_rules_and_valid_versions() {
        assert!(RULE_BOUNDS.windows(2).all(|pair| pair[0].0 < pair[1].0));
        for id in RULE_BOUNDS.iter().map(|(id, _)| id).chain(CLEANUP_RULES) {
            let rule = all_rules()
                .iter()
                .find(|rule| rule.id == *id)
                .unwrap_or_else(|| panic!("unregistered upgrade rule {id}"));
            assert!(has_versioned_rules(rule.pack), "{id}");
        }
        for &(id, _) in RULE_BOUNDS {
            let bounds = rule_bounds(id).expect("sorted rule lookup");
            assert!(!bounds.contains(&version("0")), "{id}");
        }
    }

    #[test]
    fn names_and_versions_use_distribution_and_pep440_normalization() {
        let targets = Targets::parse(&["SKLEARN=v1.7RC1".into(), "Category.Encoders=2.6.4".into()])
            .expect("valid targets");
        assert_eq!(targets.get("scikit-learn"), Some(&version("1.7rc1")));
        assert_eq!(targets.get("category_encoders"), Some(&version("2.6.4")));
    }
}
