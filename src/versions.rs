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
    /// `scikit-learn`), empty strings, and invalid PEP 440 version/specifier strings.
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
            floors.insert(canonical, Ranges::<Version>::from(specifiers));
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
        let working_dir = (!project_root.as_os_str().is_empty()).then_some(project_root);

        let mut floors: BTreeMap<PackageName, Ranges<Version>> = BTreeMap::new();
        let mut url_tainted: BTreeSet<PackageName> = BTreeSet::new();

        for item in deps {
            let Some(raw) = item.as_str() else {
                continue;
            };
            let parsed = match working_dir {
                Some(dir) => Requirement::<VerbatimUrl>::parse(raw, dir),
                None => Requirement::<VerbatimUrl>::from_str(raw),
            };
            let Ok(req) = parsed else {
                continue;
            };
            if !marker_always_active(&req.marker, py_bounds.as_ref()) {
                continue;
            }
            let pkg = canonical_distribution_name(req.name);
            match req.version_or_url {
                Some(VersionOrUrl::VersionSpecifier(specs)) => {
                    let next = Ranges::<Version>::from(specs);
                    floors
                        .entry(pkg)
                        .and_modify(|existing| *existing = existing.intersection(&next))
                        .or_insert(next);
                }
                Some(VersionOrUrl::Url(_)) => {
                    url_tainted.insert(pkg);
                }
                None => {}
            }
        }

        for pkg in url_tainted {
            floors.remove(&pkg);
        }

        Some(Self { floors })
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
        let project = value.get("project")?.as_table()?;
        Self::from_pyproject_project(project, project_root, python_version)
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

/// Parse an override value in `[library-versions]`, accepting either a PEP 440 specifier list
/// (e.g. `">=3.0"`, `">=2.0, <3.0"`, `"~=2.6"`) or a bare PEP 440 version floor (e.g. `"3.0"`,
/// interpreted as `>=3.0`).
fn parse_override_specifiers(raw: &str) -> Result<VersionSpecifiers> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("version specifier cannot be empty");
    }
    if let Ok(specs) = VersionSpecifiers::from_str(trimmed)
        && !specs.is_empty()
    {
        return Ok(specs);
    }
    if let Ok(version) = Version::from_str(trimmed) {
        let spec = VersionSpecifier::from_version(Operator::GreaterThanEqual, version)?;
        return Ok(VersionSpecifiers::from(spec));
    }
    match VersionSpecifiers::from_str(trimmed) {
        Err(err) => bail!("{err}"),
        Ok(_) => bail!("version specifier cannot be empty"),
    }
}

fn python_bounds(
    python_version: Option<PythonVersion>,
    requires_python: Option<&str>,
) -> Option<(Bound<Version>, Bound<Version>)> {
    if let Some(py) = python_version {
        let floor = Version::new([u64::from(py.major), u64::from(py.minor)]);
        return Some((Bound::Included(floor), Bound::Unbounded));
    }
    let req = requires_python?.trim();
    if req.is_empty() {
        return None;
    }
    let specs = VersionSpecifiers::from_str(req).ok()?;
    if specs.is_empty() {
        return None;
    }
    let range = release_specifiers_to_ranges(specs);
    let (lower, upper) = range.bounding_range()?;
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
    fn evaluates_pep440_lower_upper_and_unsatisfiable_bounds() {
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
        // Intersected multiple constraints (`>=5.0` and `>=6.2` -> `>=6.2`).
        assert_eq!(versions.floor_satisfies("arch", &ver("6.2")), Some(true));
        assert_eq!(versions.floor_satisfies("arch", &ver("6.3")), Some(false));
        // PEP 503 + import-root alias lookup.
        assert_eq!(versions.floor_satisfies("sklearn", &ver("1.7")), Some(true));
        assert_eq!(
            versions.floor_satisfies("scikit-learn", &ver("1.8")),
            Some(false)
        );
        // Upper bound only -> no lower bound -> unknown (`None`).
        assert_eq!(versions.floor_satisfies("sklego", &ver("0.7")), None);
        // Unsatisfiable (`>=5.0, <4.0`) -> unknown (`None`).
        assert_eq!(versions.floor_satisfies("linearmodels", &ver("4.18")), None);
        // URL-only -> unknown (`None`).
        assert_eq!(versions.floor_satisfies("mapie", &ver("1.4")), None);
        // Unpinned -> unknown (`None`).
        assert_eq!(versions.floor_satisfies("pymoo", &ver("0.6")), None);
        // Prerelease lower bound does not satisfy final release floor.
        assert_eq!(
            versions.floor_satisfies("category_encoders", &ver("2.6.4")),
            Some(false)
        );
        assert_eq!(
            versions.floor_satisfies("category_encoders", &ver("2.6")),
            Some(true)
        );
    }

    #[test]
    fn evaluates_environment_markers_conservatively() {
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
]
"#;
        // Without python-version or requires-python, every non-tautological marker is ignored.
        let no_py = LibraryVersions::from_pyproject_str(pyproject, Path::new(""), None)
            .expect("dependencies present");
        assert_eq!(no_py.floor_satisfies("pandas", &ver("3.0")), None);
        assert_eq!(no_py.floor_satisfies("numpy", &ver("2.0")), None);
        assert_eq!(no_py.floor_satisfies("scipy", &ver("1.18")), None);
        assert_eq!(no_py.floor_satisfies("arch", &ver("6.2")), None);
        assert_eq!(no_py.floor_satisfies("pymc", &ver("6.4")), None);
        assert_eq!(no_py.floor_satisfies("pymoo", &ver("0.6.1.6")), None);

        // With python-version = 3.12, markers provably true for all >=3.12 activate; others stay None.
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
        // Override `numpy = "<2.0"` suppresses inherited `numpy>=2.0` floor.
        assert_eq!(merged.floor_satisfies("numpy", &ver("2.0")), None);

        // Rejects duplicate canonical names.
        let mut dup = BTreeMap::new();
        dup.insert("sklearn".to_string(), ">=1.8".to_string());
        dup.insert("scikit-learn".to_string(), ">=1.7".to_string());
        assert!(LibraryVersions::from_overrides(&dup, "test").is_err());

        // Rejects empty, invalid specifier, invalid package name, and local bare version.
        for (pkg, spec) in [
            ("pandas", ""),
            ("pandas", "   "),
            ("pandas", "not-a-version"),
            ("pandas", "3.0+local"),
            ("bad name!", ">=1.0"),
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
