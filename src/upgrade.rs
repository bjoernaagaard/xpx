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
use crate::registry::{RuleMeta, Severity};
use crate::versions::{LibraryVersions, normalize_distribution_name};

#[derive(Debug, Clone, Default)]
pub struct Targets(BTreeMap<PackageName, Version>);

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
            let version = version
                .parse::<Version>()
                .with_context(|| format!("invalid version in --target `{arg}`"))?;
            match targets.entry(name) {
                std::collections::btree_map::Entry::Occupied(entry) => {
                    bail!("duplicate --target for `{}`", entry.key());
                }
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(version);
                }
            }
        }
        Ok(Self(targets))
    }

    pub(crate) fn get(&self, name: &str) -> Option<&Version> {
        if self.0.is_empty() {
            return None;
        }
        self.0.get(&normalize_distribution_name(name).ok()?)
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
        if active || unlock {
            d.impact = Some(Box::new(Impact {
                bounds: bounds.unwrap_or_default(),
                active_at_declared_floor: bounds.zip(baseline).map(|(b, v)| b.contains(v)),
                active,
                replacement: eligible,
                unlock,
            }));
        }
    }
}

// Uniform intervals and defaults for families whose exceptions are tagged at the match site.
// Mixed families with unbounded cases have no default. Keep unrelated checks out of the report.
fn rule_bounds(id: &str) -> Option<Bounds> {
    let since = match id {
        "arch/arch-unseeded-draws" => "5.0",
        "arch/opt-bandwidth-as-bandwidth" => "9.0",
        "arch/reindex-is-default" => "6.2",
        "arch/removed-in-arch" => "8.0",
        "category_encoders/cols-left-to-dtype" => "2.10",
        "category_encoders/removed-in-category-encoders" => "2.0",
        "cvxpy/star-matmul" => "1.1",
        "mapie/removed-in-mapie" => "1.0",
        "numpy/removed-in-numpy-2"
        | "numpy/deprecated-in-numpy-2"
        | "numpy/log-of-det"
        | "numpy/unpackbits-popcount"
        | "numpy/vecdot" => "2.0",
        "pandas/chained-assignment"
        | "pandas/inplace-on-column"
        | "pandas/write-through-values"
        | "pandas/stack-dropna"
        | "pandas/day-frequency-with-time-zone"
        | "pandas/merge-indicator-anti-join"
        | "pandas/reduction-level-argument"
        | "pandas/deprecated-in-pandas-3"
        | "pandas/object-dtype-check"
        | "pandas/datetime-unit-check"
        | "pandas/epoch-from-int-cast"
        | "pandas/positional-key-on-labels"
        | "pandas/mixed-offsets-without-utc" => "3.0",
        "pandas/filter-items" | "pandas/concat-then-category" => "3.1",
        "pymc/deprecated-nuts-sampler-kwargs"
        | "pymc/deprecated-return-inferencedata-false"
        | "pymc/removed-data-container" => "6.0",
        "pymc/removed-sd-parameter" => "5.0",
        "pymoo/algorithm-read-after-minimize"
        | "pymoo/constraint-not-declared"
        | "pymoo/elementwise-runner"
        | "pymoo/evaluate-returns-value"
        | "pymoo/has-terminated-assignment"
        | "pymoo/hv-reference-point"
        | "pymoo/ignored-problem-keyword"
        | "pymoo/indicator-normalize-ignored"
        | "pymoo/mutation-prob-per-individual"
        | "pymoo/n-constr-keyword"
        | "pymoo/objectives-stacked-by-row"
        | "pymoo/positional-problem-bounds"
        | "pymoo/reused-algorithm-without-copy"
        | "pymoo/setup-positional-termination" => "0.6",
        "pymoo/moead-arguments" => "0.5",
        "pymoo/numpy-seed-ignored" => "0.6.1.6",
        "scipy/ckdtree" => "1.6",
        "scipy/rng-keyword" => "1.15",
        "skfolio/skfolio-cost-periodicity"
        | "skfolio/skfolio-cpcv-zero-purge"
        | "skfolio/skfolio-estimator-on-optimizer"
        | "skfolio/skfolio-invalid-convex-bounds"
        | "skfolio/skfolio-string-enum-option"
        | "skfolio/skfolio-unseeded-estimator" => "1.14.4",
        "sklego/removed-in-sklego" => "0.8",
        "statsmodels/deprecated-var-seed" | "statsmodels/removed-tsa-arguments" => "0.15",
        "xgboost/removed-gpu-hist" => "3.1.0",
        _ => return None,
    };
    Some(Bounds {
        since: Some(since),
        until: None,
    })
}

#[derive(Debug, Clone)]
pub(crate) struct Impact {
    bounds: Bounds,
    active: bool,
    active_at_declared_floor: Option<bool>,
    replacement: Option<Replacement>,
    unlock: bool,
}

#[derive(Serialize)]
struct Group<'a, T> {
    library: &'a str,
    target_version: &'a Version,
    breaking: Vec<T>,
    cleanup: Vec<T>,
    unlocked_fixes: Vec<T>,
}

impl Impact {
    fn cleanup(d: &Diagnostic) -> bool {
        matches!(d.severity, Severity::Info | Severity::Hint)
            || matches!(
                d.rule.id,
                "arch/reindex-is-default"
                    | "numpy/vecdot"
                    | "numpy/unpackbits-popcount"
                    | "pandas/merge-indicator-anti-join"
                    | "pandas/concat-then-category"
            )
    }
}

impl Targets {
    // Run after notebook filtering, which can discard an otherwise valid fix.
    pub fn retain_findings(&self, summary: &mut CheckSummary) {
        summary.diagnostics.retain_mut(|d| {
            let Some(impact) = &mut d.impact else {
                return false;
            };
            if d.fix.is_none() {
                impact.unlock = false;
                impact.replacement = None;
            }
            impact.active || impact.unlock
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
            .map(|(name, version)| {
                (
                    name,
                    Group {
                        library: name.as_ref(),
                        target_version: version,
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
            if impact.active
                && let Ok(name) = normalize_distribution_name(d.rule.pack.as_str())
                && let Some(group) = groups.get_mut(&name)
            {
                let bucket = if Impact::cleanup(d) {
                    &mut group.cleanup
                } else {
                    &mut group.breaking
                };
                bucket.push(item(i, d, impact));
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

    pub fn render(&self, summary: &CheckSummary, format: OutputFormat) -> Result<String> {
        if format == OutputFormat::Json {
            return self.json(summary);
        }
        let mut out = String::new();
        for group in self.groups(summary, |_, d, _| d) {
            writeln!(out, "{}={}", group.library, group.target_version)?;
            for (heading, findings) in [
                ("Will break / deprecated at target", group.breaking),
                ("Newly redundant / cleanup opportunities", group.cleanup),
                ("Newly unlockable safe fixes", group.unlocked_fixes),
            ] {
                writeln!(out, "  {heading} ({})", findings.len())?;
                for d in findings {
                    writeln!(
                        out,
                        "    {}:{} [{}] {}",
                        d.path.display(),
                        report_location(&summary.notebooks, &d.path, d.location),
                        d.rule.id,
                        d.message
                    )?;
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
            bounds: impact.bounds,
            active_at_declared_floor: impact.active_at_declared_floor,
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
                d.impact.as_ref().is_some_and(|impact| impact.active),
                active
            );
            assert_eq!(
                d.impact.as_ref().is_some_and(|impact| impact.unlock),
                unlocked
            );
        }
    }

    #[test]
    fn names_and_versions_use_distribution_and_pep440_normalization() {
        let targets = Targets::parse(&["SKLEARN=v1.7RC1".into(), "Category.Encoders=2.6.4".into()])
            .expect("valid targets");
        assert_eq!(targets.get("scikit-learn"), Some(&version("1.7rc1")));
        assert_eq!(targets.get("category_encoders"), Some(&version("2.6.4")));
        assert!(Targets::parse(&["sklearn=1.5".into(), "scikit_LEARN=1.6".into()]).is_err());
    }
}
