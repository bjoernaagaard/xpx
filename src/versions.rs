use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound;
use std::path::Path;
use std::str::FromStr;

use anyhow::{Result, bail};
use pep440_rs::{
    Operator, Version, VersionSpecifier, VersionSpecifiers, release_specifiers_to_ranges,
};
use pep508_rs::{MarkerTree, PackageName, Requirement, VerbatimUrl, VersionOrUrl};
use ruff_python_ast::PythonVersion;
use version_ranges::Ranges;

/// Explicit mapping for packs / Python import roots whose `PyPI` distribution name differs from
/// their PEP 503-normalized import name.
const IMPORT_ROOT_TO_DIST: &[(&str, &str)] = &[
    ("hamilton", "sf-hamilton"),
    ("sklearn", "scikit-learn"),
    ("sklego", "scikit-lego"),
];

/// Map a PEP 503-normalized package or import-root name to its canonical `PyPI` distribution name.
#[must_use]
pub fn canonical_distribution_name(name: PackageName) -> PackageName {
    if let Some(&(_, dist)) = IMPORT_ROOT_TO_DIST
        .iter()
        .find(|&&(alias, _)| alias == name.as_ref())
    {
        return PackageName::from_str(dist).expect("static canonical distribution name is valid");
    }
    name
}

/// Parse and normalize a distribution name or import root (e.g. `scikit_learn` or `sklearn` ->
/// `scikit-learn`) using PEP 503 normalization plus [`IMPORT_ROOT_TO_DIST`].
pub fn normalize_distribution_name(raw: &str) -> Result<PackageName, pep508_rs::InvalidNameError> {
    PackageName::from_str(raw).map(canonical_distribution_name)
}

/// Returns `true` if a parsed `pyproject.toml` table defines a Python project boundary
/// (`[project]`, `[tool.poetry]`, or `[build-system]`), stopping parent dependency floor
/// inheritance.
#[must_use]
pub fn has_project_boundary(doc: &toml::Value) -> bool {
    doc.get("project").is_some_and(toml::Value::is_table)
        || doc.get("build-system").is_some_and(toml::Value::is_table)
        || doc
            .get("tool")
            .and_then(toml::Value::as_table)
            .and_then(|tool| tool.get("poetry"))
            .is_some_and(toml::Value::is_table)
}

/// Declared minimum library version ranges extracted from `pyproject.toml` `[project].dependencies`
/// and optional `[tool.xpx.library-versions]` / `[library-versions]` overrides.
///
/// Never populated from lockfiles (`uv.lock`, `poetry.lock`, etc.) or installed environments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LibraryVersions {
    floors: BTreeMap<PackageName, Ranges<Version>>,
}

impl LibraryVersions {
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.floors.is_empty()
    }

    /// Return the effective allowed version range for `dist_or_pack`, if declared.
    #[must_use]
    pub fn range_for(&self, dist_or_pack: &str) -> Option<&Ranges<Version>> {
        if self.floors.is_empty() {
            return None;
        }
        let pkg = normalize_distribution_name(dist_or_pack).ok()?;
        self.floors.get(&pkg)
    }

    /// Returns `Some(true)` if the declared version constraints for `dist_or_pack` are satisfiable
    /// and provably imply every supported version is `>= min_version`, `Some(false)` if a lower
    /// bound is declared but does not reach `min_version`, or `None` if no satisfiable lower bound
    /// is known (unknown package, marker-gated only, upper-bound only, URL-only, or unsatisfiable).
    #[must_use]
    pub fn floor_satisfies(&self, dist_or_pack: &str, min_version: &Version) -> Option<bool> {
        let range = self.range_for(dist_or_pack)?;
        if range.is_empty() {
            return None;
        }
        let (lower, _upper) = range.bounding_range()?;
        match lower {
            Bound::Included(v) | Bound::Excluded(v) => Some(v >= min_version),
            Bound::Unbounded => None,
        }
    }

    /// Parse and strictly validate `[library-versions]` / `[tool.xpx.library-versions]` overrides.
    ///
    /// Rejects invalid package names, duplicate canonical package keys (e.g. both `sklearn` and
    /// `scikit-learn`), empty strings, invalid PEP 440 version/specifier strings, and extreme
    /// components that would overflow range upper bounds.
    pub fn from_overrides(raw: &BTreeMap<String, String>, label: &str) -> Result<Self> {
        let mut floors = BTreeMap::new();
        let mut seen: BTreeMap<PackageName, &str> = BTreeMap::new();

        for (raw_name, raw_spec) in raw {
            let canonical = normalize_distribution_name(raw_name).map_err(|err| {
                anyhow::anyhow!(
                    "invalid {label}: invalid package name `{raw_name}` in `library-versions`: {err}"
                )
            })?;
            if let Some(prev) = seen.insert(canonical.clone(), raw_name.as_str()) {
                bail!(
                    "invalid {label}: duplicate package `{canonical}` in `library-versions` \
                     (both `{prev}` and `{raw_name}` normalize to `{canonical}`)"
                );
            }
            let specifiers = parse_override_specifiers(raw_spec).map_err(|err| {
                anyhow::anyhow!(
                    "invalid {label}: invalid version specifier `{raw_spec}` for `{raw_name}` in \
                     `library-versions`: {err}"
                )
            })?;
            if !specifiers_safe_for_ranges(&specifiers) {
                bail!(
                    "invalid {label}: version specifier `{raw_spec}` for `{raw_name}` in \
                     `library-versions` contains an out-of-range version component"
                );
            }
            // Conservatively withhold ambiguous local-version ranges (`!=2.0` vs `==2.0+local`).
            let range = if specifiers.iter().any(|s| s.version().is_local()) {
                Ranges::empty()
            } else {
                Ranges::<Version>::from(specifiers)
            };
            floors.insert(canonical, range);
        }

        Ok(Self { floors })
    }

    /// Extract conservative declared floors from a `pyproject.toml` `[project]` table.
    ///
    /// Returns `None` when `[project].dependencies` is absent or not an array so callers can
    /// distinguish an undeclared table from an explicit empty dependency list.
    #[must_use]
    pub fn from_pyproject_project(
        project: &toml::Table,
        project_root: &Path,
        python_version: Option<PythonVersion>,
    ) -> Option<Self> {
        let deps = project.get("dependencies")?.as_array()?;
        let requires_python = project.get("requires-python").and_then(toml::Value::as_str);
        let py_bounds = python_bounds(python_version, requires_python);

        let mut floors: BTreeMap<PackageName, Ranges<Version>> = BTreeMap::new();
        let mut tainted: BTreeSet<PackageName> = BTreeSet::new();

        for item in deps {
            let Some(raw) = item.as_str() else {
                continue;
            };
            // Guard upstream `pep508_rs 0.9.2` marker algebra issues before parsing:
            // (1) `python_version > '3.<u64::MAX>'` overflows/wraps `minor + 1` inside marker
            //     simplification, and
            // (2) `python_version ~= '3.11.0'` strips trailing zeros to `~=3.11`, broadening it
            //     to cover `3.12`. Conservatively skip any requirement with such a marker clause.
            if has_unsafe_marker_clause(raw) {
                continue;
            }
            // Record parser warnings: `pep508_rs` discards unsupported/malformed marker
            // expressions (turning them into `MarkerTree::TRUE`), so any warning must suppress
            // floor extraction for that requirement.
            let mut had_marker_warning = false;
            let mut reporter = |_kind, _msg| {
                had_marker_warning = true;
            };
            let Ok(req) =
                Requirement::<VerbatimUrl>::parse_reporter(raw, project_root, &mut reporter)
            else {
                continue;
            };
            if had_marker_warning || !marker_always_active(&req.marker, py_bounds.as_ref()) {
                continue;
            }
            let pkg = canonical_distribution_name(req.name);
            match req.version_or_url {
                Some(VersionOrUrl::VersionSpecifier(specs)) => {
                    if !specifiers_safe_for_ranges(&specs)
                        || specs.iter().any(|s| s.version().is_local())
                    {
                        tainted.insert(pkg);
                        continue;
                    }
                    let next = Ranges::<Version>::from(specs);
                    floors
                        .entry(pkg)
                        .and_modify(|existing| *existing = existing.intersection(&next))
                        .or_insert(next);
                }
                Some(VersionOrUrl::Url(_)) => {
                    tainted.insert(pkg);
                }
                None => {}
            }
        }

        for pkg in tainted {
            floors.remove(&pkg);
        }

        Some(Self { floors })
    }

    /// Extract declared floors from a parsed `pyproject.toml` document.
    #[must_use]
    pub fn from_pyproject_doc(
        doc: &toml::Value,
        project_root: &Path,
        python_version: Option<PythonVersion>,
    ) -> Option<Self> {
        let project = doc.get("project")?.as_table()?;
        Self::from_pyproject_project(project, project_root, python_version)
    }

    /// Extract declared floors from raw `pyproject.toml` text, returning `None` if parsing fails
    /// or `[project].dependencies` is absent.
    #[must_use]
    pub fn from_pyproject_str(
        content: &str,
        project_root: &Path,
        python_version: Option<PythonVersion>,
    ) -> Option<Self> {
        let value: toml::Value = toml::from_str(content).ok()?;
        Self::from_pyproject_doc(&value, project_root, python_version)
    }

    /// Combine `base` floors (from `pyproject.toml` `[project].dependencies`) with explicit
    /// `overrides` (from `[tool.xpx.library-versions]` / `[library-versions]`).
    ///
    /// Per-package entries in `overrides` replace any inherited floor from `base`.
    #[must_use]
    pub fn merge(mut base: Self, overrides: &Self) -> Self {
        for (pkg, range) in &overrides.floors {
            base.floors.insert(pkg.clone(), range.clone());
        }
        base
    }
}

/// Guard against upstream `pep508_rs 0.9.2` marker parser/algebra issues before parsing:
/// - Oversized markers or deeply nested parentheses (`"(" * 4000`) can overflow the stack or blow
///   up memory in the recursive marker parser / decision diagram.
/// - `u64::MAX` segments inside a marker overflow/wrap `minor + 1` in `python_version_to_full_version`.
/// - `~=` strips trailing zeros (`~= '3.11.0'` -> `~= '3.11'`), and `===` normalizes to `==.*`.
/// - `in` / `not in` on `python_version` uses version equality instead of PEP 508 substring semantics.
/// - `extra` has no valid meaning in `[project].dependencies` and causes exponential BDD blow-up.
/// - Wildcard, `v`-prefixed, whitespace-padded, or non-final version literals in markers (e.g.
///   `'3.11.0.*'`, `'v3.11.post1'`, `' 3.11.post1'`) are mis-normalized by `algebra.rs`.
fn has_unsafe_marker_clause(raw: &str) -> bool {
    let Some((_, marker)) = raw.split_once(';') else {
        return false;
    };
    marker.len() > 2048
        || exceeds_paren_depth(marker, 64)
        || marker.contains("~=")
        || marker.contains("===")
        || contains_u64_max_component(marker)
        || marker_has_disallowed_keyword(marker)
        || marker_has_non_plain_version_literal(marker)
}

fn exceeds_paren_depth(marker: &str, limit: usize) -> bool {
    let bytes = marker.as_bytes();
    let mut depth: usize = 0;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\'' || b == b'"' {
            i += 1;
            while i < bytes.len() && bytes[i] != b {
                i += 1;
            }
            i = i.saturating_add(1);
            continue;
        }
        if b == b'(' {
            depth += 1;
            if depth > limit {
                return true;
            }
        } else if b == b')' {
            depth = depth.saturating_sub(1);
        }
        i += 1;
    }
    false
}

/// Returns `true` if `marker` contains the unquoted `in` (substring semantics) or `extra`
/// (irrelevant in `[project].dependencies` and prone to BDD blow-up in `pep508_rs`) keyword.
fn marker_has_disallowed_keyword(marker: &str) -> bool {
    let bytes = marker.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\'' || b == b'"' {
            i += 1;
            while i < bytes.len() && bytes[i] != b {
                i += 1;
            }
            i = i.saturating_add(1);
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if matches!(&bytes[start..i], b"in" | b"extra") {
                return true;
            }
            continue;
        }
        i += 1;
    }
    false
}

fn contains_u64_max_component(text: &str) -> bool {
    const U64_MAX_STR: &str = "18446744073709551615";
    text.split(|c: char| !c.is_ascii_digit())
        .any(|run| run.trim_start_matches('0') == U64_MAX_STR)
}

/// Returns `true` if any quoted version-like literal in `marker` uses leading/trailing whitespace,
/// a `v`/`V` prefix, or any character outside ASCII digits and `.` (such as `*`, `post`, `dev`,
/// `rc`, `+`).
fn marker_has_non_plain_version_literal(marker: &str) -> bool {
    let bytes = marker.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let quote = bytes[i];
        if quote == b'\'' || quote == b'"' {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && bytes[end] != quote {
                end += 1;
            }
            if end < bytes.len() && start < end {
                let inner = &bytes[start..end];
                let trimmed = inner.trim_ascii();
                let (has_v, body) = match trimmed.first() {
                    Some(b'v' | b'V') => (true, &trimmed[1..]),
                    _ => (false, trimmed),
                };
                if body.first().is_some_and(u8::is_ascii_digit)
                    && (trimmed.len() != inner.len()
                        || has_v
                        || body.iter().any(|&b| !b.is_ascii_digit() && b != b'.'))
                {
                    return true;
                }
            }
            i = end.saturating_add(1);
        } else {
            i += 1;
        }
    }
    false
}

/// Guard against `u64::MAX` overflow inside `pep440_rs`'s `Ranges<Version>` conversion
/// (`TildeEqual`, `EqualStar`, `NotEqualStar`, and `GreaterThan` increment a version component).
fn specifiers_safe_for_ranges(specs: &VersionSpecifiers) -> bool {
    specs.iter().all(|spec| {
        let v = spec.version();
        match spec.operator() {
            Operator::TildeEqual => {
                let release = v.release();
                release.len() >= 2 && release[release.len() - 2] < u64::MAX
            }
            Operator::EqualStar | Operator::NotEqualStar => {
                v.release().last().is_none_or(|&n| n < u64::MAX)
                    && v.post().is_none_or(|n| n < u64::MAX)
                    && v.pre().is_none_or(|p| p.number < u64::MAX)
            }
            Operator::GreaterThan => {
                v.dev().is_none_or(|n| n < u64::MAX) && v.post().is_none_or(|n| n < u64::MAX)
            }
            Operator::Equal
            | Operator::ExactEqual
            | Operator::NotEqual
            | Operator::LessThan
            | Operator::LessThanEqual
            | Operator::GreaterThanEqual => true,
        }
    })
}

/// Parse an override value in `[library-versions]`, accepting either a PEP 440 specifier list
/// (e.g. `">=3.0"`, `">=2.0, <3.0"`, `"~=2.6"`) or a bare PEP 440 version floor (e.g. `"3.0"`,
/// interpreted as `>=3.0`).
fn parse_override_specifiers(raw: &str) -> Result<VersionSpecifiers> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("version specifier cannot be empty");
    }
    match VersionSpecifiers::from_str(trimmed) {
        Ok(specs) if !specs.is_empty() => Ok(specs),
        Ok(_) => bail!("version specifier cannot be empty"),
        Err(spec_err) => {
            if let Ok(version) = Version::from_str(trimmed) {
                let spec = VersionSpecifier::from_version(Operator::GreaterThanEqual, version)?;
                return Ok(VersionSpecifiers::from(spec));
            }
            bail!("{spec_err}")
        }
    }
}

/// Compute the conservative Python version bounding range for simplifying `python_version`
/// markers. When both `python-version` and `[project].requires-python` are present, takes their
/// union so markers must hold across both declared Python support sets.
fn python_bounds(
    python_version: Option<PythonVersion>,
    requires_python: Option<&str>,
) -> Option<(Bound<Version>, Bound<Version>)> {
    let cfg_range = python_version
        .map(|py| Ranges::higher_than(Version::new([u64::from(py.major), u64::from(py.minor)])));
    let req_range = match requires_python.map(str::trim).filter(|s| !s.is_empty()) {
        None => None,
        Some(trimmed) => {
            let specs = VersionSpecifiers::from_str(trimmed).ok()?;
            // `release_specifiers_to_ranges` strips prerelease/post/local segments (e.g.
            // `!=3.11rc1` would become `!=3.11`, excluding final 3.11.0). Decline simplifying
            // markers whenever `requires-python` uses non-release specifiers or unsafe bounds.
            if specs.is_empty()
                || !specifiers_safe_for_ranges(&specs)
                || specs.iter().any(|s| {
                    let v = s.version();
                    v.any_prerelease() || v.is_post() || v.is_local()
                })
            {
                return None;
            }
            let range = release_specifiers_to_ranges(specs);
            if range.is_empty() {
                return None;
            }
            Some(range)
        }
    };

    let combined = match (cfg_range, req_range) {
        (Some(a), Some(b)) => a.union(&b),
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return None,
    };
    let (lower, upper) = combined.bounding_range()?;
    Some((lower.cloned(), upper.cloned()))
}

fn marker_always_active(
    marker: &MarkerTree,
    py_bounds: Option<&(Bound<Version>, Bound<Version>)>,
) -> bool {
    if marker.is_true() {
        return true;
    }
    let Some((lower, upper)) = py_bounds else {
        return false;
    };
    marker
        .clone()
        .simplify_python_versions(lower.as_ref(), upper.as_ref())
        .is_true()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ver(s: &str) -> Version {
        Version::from_str(s).expect("valid test version")
    }

    #[test]
    fn normalizes_pep503_and_import_root_aliases() {
        assert_eq!(
            normalize_distribution_name("scikit_learn")
                .expect("valid")
                .as_ref(),
            "scikit-learn"
        );
        assert_eq!(
            normalize_distribution_name("sklearn")
                .expect("valid")
                .as_ref(),
            "scikit-learn"
        );
        assert_eq!(
            normalize_distribution_name("sklego")
                .expect("valid")
                .as_ref(),
            "scikit-lego"
        );
        assert_eq!(
            normalize_distribution_name("Category_Encoders")
                .expect("valid")
                .as_ref(),
            "category-encoders"
        );
        assert_eq!(
            normalize_distribution_name("PyMC").expect("valid").as_ref(),
            "pymc"
        );
    }

    #[test]
    fn evaluates_pep440_lower_upper_unsatisfiable_local_and_overflow_bounds() {
        let pyproject = r#"
[project]
name = "demo"
dependencies = [
    "pandas>=3.0, <4.0",
    "numpy~=2.0",
    "scipy==1.18.0",
    "pymc>6.4",
    "arch>=5.0",
    "arch>=6.2",
    "scikit_learn>=1.7, <1.9",
    "sklego<0.9",
    "linearmodels>=5.0, <4.0",
    "mapie @ https://example.com/mapie-1.4.1.whl",
    "pymoo",
    "category-encoders>=2.6.4a1",
    "polars==18446744073709551615.*",
    "shap>=2.0, !=2.0, ==2.0+local",
]
"#;
        let versions = LibraryVersions::from_pyproject_str(pyproject, Path::new(""), None)
            .expect("dependencies table present");

        assert_eq!(versions.floor_satisfies("pandas", &ver("3.0")), Some(true));
        assert_eq!(versions.floor_satisfies("pandas", &ver("3.1")), Some(false));
        assert_eq!(versions.floor_satisfies("numpy", &ver("2.0")), Some(true));
        assert_eq!(versions.floor_satisfies("numpy", &ver("2.1")), Some(false));
        assert_eq!(versions.floor_satisfies("scipy", &ver("1.18")), Some(true));
        assert_eq!(versions.floor_satisfies("scipy", &ver("1.19")), Some(false));
        assert_eq!(versions.floor_satisfies("pymc", &ver("6.4")), Some(true));
        assert_eq!(versions.floor_satisfies("pymc", &ver("6.4.1")), Some(false));
        assert_eq!(versions.floor_satisfies("arch", &ver("6.2")), Some(true));
        assert_eq!(versions.floor_satisfies("arch", &ver("6.3")), Some(false));
        assert_eq!(versions.floor_satisfies("sklearn", &ver("1.7")), Some(true));
        assert_eq!(
            versions.floor_satisfies("scikit-learn", &ver("1.8")),
            Some(false)
        );
        assert_eq!(versions.floor_satisfies("sklego", &ver("0.7")), None);
        assert_eq!(versions.floor_satisfies("linearmodels", &ver("4.18")), None);
        assert_eq!(versions.floor_satisfies("mapie", &ver("1.4")), None);
        assert_eq!(versions.floor_satisfies("pymoo", &ver("0.6")), None);
        assert_eq!(
            versions.floor_satisfies("category_encoders", &ver("2.6.4")),
            Some(false)
        );
        assert_eq!(
            versions.floor_satisfies("category_encoders", &ver("2.6")),
            Some(true)
        );
        // Extreme u64::MAX wildcard and ambiguous local-version ranges never panic and yield None.
        assert_eq!(versions.floor_satisfies("polars", &ver("1.0")), None);
        assert_eq!(versions.floor_satisfies("shap", &ver("2.0")), None);
    }

    #[test]
    fn evaluates_environment_markers_conservatively_including_discarded_and_requires_python() {
        let pyproject = r#"
[project]
name = "demo"
dependencies = [
    "pandas>=3.0 ; sys_platform == 'linux'",
    "numpy>=2.0 ; python_version >= '3.11'",
    "scipy>=1.18 ; python_version >= '3.13'",
    "arch>=6.2 ; python_version >= '3.11' and sys_platform == 'linux'",
    "pymc>=6.4 ; extra == 'bayes'",
    "pymoo>=0.6.1.6 ; python_version >= '3.11' or sys_platform == 'win32'",
    "sklego>=0.9 ; python_version in '3.11,3.12'",
    "mapie>=1.4 ; platform_system ~= 'Linux'",
]
"#;
        // Without python-version or requires-python, every non-tautological or warning-discarded
        // marker is ignored.
        let no_py = LibraryVersions::from_pyproject_str(pyproject, Path::new(""), None)
            .expect("dependencies present");
        for pkg in [
            "pandas", "numpy", "scipy", "arch", "pymc", "pymoo", "sklego", "mapie",
        ] {
            assert_eq!(
                no_py.floor_satisfies(pkg, &ver("0.1")),
                None,
                "{pkg} should remain None without proven Python floor"
            );
        }

        // With python-version = 3.12, markers provably true for >=3.12 activate; discarded markers
        // (`python_version in '3.11,3.12'`, `platform_system ~= 'Linux'`) still stay None.
        let py312 = LibraryVersions::from_pyproject_str(
            pyproject,
            Path::new(""),
            Some(PythonVersion::PY312),
        )
        .expect("dependencies present");
        assert_eq!(py312.floor_satisfies("pandas", &ver("3.0")), None);
        assert_eq!(py312.floor_satisfies("numpy", &ver("2.0")), Some(true));
        assert_eq!(py312.floor_satisfies("scipy", &ver("1.18")), None);
        assert_eq!(py312.floor_satisfies("arch", &ver("6.2")), None);
        assert_eq!(py312.floor_satisfies("pymc", &ver("6.4")), None);
        assert_eq!(py312.floor_satisfies("pymoo", &ver("0.6.1.6")), Some(true));
        assert_eq!(py312.floor_satisfies("sklego", &ver("0.9")), None);
        assert_eq!(py312.floor_satisfies("mapie", &ver("1.4")), None);

        // When `requires-python = ">=3.9"` is lower than configured `python-version = "3.13"`,
        // the union keeps the conservative lower bound `3.9` so `python_version >= '3.11'` does
        // not activate.
        let lower_req = r#"
[project]
name = "demo"
requires-python = ">=3.9"
dependencies = [
    "numpy>=2.0 ; python_version >= '3.11'",
    "pandas>=3.0 ; python_version >= '3.9'",
]
"#;
        let combined = LibraryVersions::from_pyproject_str(
            lower_req,
            Path::new(""),
            Some(PythonVersion::PY313),
        )
        .expect("dependencies present");
        assert_eq!(combined.floor_satisfies("numpy", &ver("2.0")), None);
        assert_eq!(combined.floor_satisfies("pandas", &ver("3.0")), Some(true));

        // Upstream `pep508_rs 0.9.2` marker parser/algebra guards:
        // (1) `u64::MAX` inside a marker must not panic or wrap to `>=3.0`,
        // (2) `~=` inside a marker (`~= '3.11.0'`) must not broaden across 3.12,
        // (3) wildcards (`!= '3.11.0.*'`, `!= 'v3.11.0.*'`), post-releases (`'3.11.post1'`,
        //     `'v3.11.post1'`, `' 3.11.post1'`), and `not in` substring markers must stay inactive,
        // (4) deeply nested parentheses must not overflow the stack.
        let deep_parens = format!(
            "arch>=6.2 ; {}python_version >= '3.10'{}",
            "(".repeat(4000),
            ")".repeat(4000)
        );
        let many_extras = format!(
            "pymc>=6.4 ; {}",
            (0..2500)
                .map(|i| format!("extra == 'e{i}'"))
                .collect::<Vec<_>>()
                .join(" and ")
        );
        let marker_edge = format!(
            r#"
[project]
name = "demo"
requires-python = ">=3.11,<3.13"
dependencies = [
    "numpy>=1.26",
    "numpy>=2 ; python_version > '3.18446744073709551615'",
    "numpy>=2 ; python_version != '3.11.0.*'",
    "numpy>=2 ; python_version != 'v3.11.0.*'",
    "numpy>=2 ; python_version not in '3.110'",
    "numpy>=2 ; python_version === '3.11.0'",
    "scipy>=1.15 ; python_version >= '3.11.post1'",
    "scipy>=1.15 ; python_version >= 'v3.11.post1'",
    "scipy>=1.15 ; python_version >= ' 3.11.post1'",
    "pandas>=2",
    "pandas>=3 ; python_version ~= '3.11.0'",
    "{deep_parens}",
    "{many_extras}",
]
"#
        );
        let guarded = LibraryVersions::from_pyproject_str(&marker_edge, Path::new(""), None)
            .expect("dependencies present");
        assert_eq!(guarded.floor_satisfies("numpy", &ver("1.26")), Some(true));
        assert_eq!(guarded.floor_satisfies("numpy", &ver("2.0")), Some(false));
        assert_eq!(guarded.floor_satisfies("scipy", &ver("1.15")), None);
        assert_eq!(guarded.floor_satisfies("arch", &ver("6.2")), None);
        assert_eq!(guarded.floor_satisfies("pymc", &ver("6.4")), None);
        assert_eq!(guarded.floor_satisfies("pandas", &ver("2.0")), Some(true));
        assert_eq!(guarded.floor_satisfies("pandas", &ver("3.0")), Some(false));

        // `requires-python` containing a prerelease exclusion (`!=3.11rc1`) must not strip the
        // prerelease suffix and exclude final 3.11.0.
        let prerelease_req = r#"
[project]
name = "demo"
requires-python = ">=3.11,!=3.11rc1"
dependencies = [
    "numpy>=1.23",
    "numpy>=2 ; python_full_version > '3.11'",
]
"#;
        let pre = LibraryVersions::from_pyproject_str(prerelease_req, Path::new(""), None)
            .expect("dependencies present");
        assert_eq!(pre.floor_satisfies("numpy", &ver("1.23")), Some(true));
        assert_eq!(pre.floor_satisfies("numpy", &ver("2.0")), Some(false));
    }

    #[test]
    fn validates_override_table_strictly_and_merges_with_precedence() {
        let mut raw = BTreeMap::new();
        raw.insert("pandas".to_string(), "3.0".to_string());
        raw.insert("sklearn".to_string(), ">=1.8, <2.0".to_string());
        raw.insert("numpy".to_string(), "<2.0".to_string());
        let overrides = LibraryVersions::from_overrides(&raw, "test").expect("valid overrides");

        let base = LibraryVersions::from_pyproject_str(
            "[project]\ndependencies = [\"pandas>=2.0\", \"numpy>=2.0\", \"scipy>=1.15\"]\n",
            Path::new(""),
            None,
        )
        .expect("base deps");

        let merged = LibraryVersions::merge(base, &overrides);
        assert_eq!(merged.floor_satisfies("pandas", &ver("3.0")), Some(true));
        assert_eq!(merged.floor_satisfies("sklearn", &ver("1.8")), Some(true));
        assert_eq!(merged.floor_satisfies("scipy", &ver("1.15")), Some(true));
        assert_eq!(merged.floor_satisfies("numpy", &ver("2.0")), None);

        // Rejects duplicate canonical names.
        let mut dup = BTreeMap::new();
        dup.insert("sklearn".to_string(), ">=1.8".to_string());
        dup.insert("scikit-learn".to_string(), ">=1.7".to_string());
        assert!(LibraryVersions::from_overrides(&dup, "test").is_err());

        // Rejects empty, invalid specifier, invalid package name, local bare version, and u64::MAX overflow.
        for (pkg, spec) in [
            ("pandas", ""),
            ("pandas", "   "),
            ("pandas", "not-a-version"),
            ("pandas", "3.0+local"),
            ("bad name!", ">=1.0"),
            ("numpy", "==18446744073709551615.*"),
            ("numpy", "~=18446744073709551615.0"),
        ] {
            let mut bad = BTreeMap::new();
            bad.insert(pkg.to_string(), spec.to_string());
            assert!(
                LibraryVersions::from_overrides(&bad, "test").is_err(),
                "expected `{pkg} = {spec}` to fail validation"
            );
        }
    }
}
