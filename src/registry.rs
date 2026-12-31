use std::sync::LazyLock;

use anyhow::{Result, bail};
use rustc_hash::FxHashSet;
use serde::{Serialize, Serializer};

// Pack order determines both the bit positions and the order of hook dispatch.
// An empty import-root list means the pack runs on every file.
macro_rules! define_packs {
    ($target:ident) => {
        $crate::registry::define_packs!(@$target {
            Arch ["arch"] arch(check_stmt, check_expr, check_call, check_attribute);
            CategoryEncoders ["category_encoders"] category_encoders(check_expr, check_call);
            Cvxpy ["cvxpy"] cvxpy(check_stmt, check_expr, check_call);
            Dspy ["dspy"] dspy(check_call);
            Effector ["effector"] effector(check_call);
            FeatureEngine ["feature_engine"] feature_engine(check_call);
            Fippy ["fippy"] fippy(check_call);
            Glum ["glum"] glum(check_call);
            Hamilton ["hamilton"] hamilton(check_module);
            Interpret ["interpret"] interpret(check_call);
            Lightgbm ["lightgbm"] lightgbm(check_stmt, check_call);
            Linearmodels ["linearmodels"] linearmodels(check_stmt, check_call, check_attribute);
            Mapie ["mapie"] mapie(check_stmt, check_expr, check_call);
            ModelDiagnostics ["model_diagnostics"] model_diagnostics(check_call);
            Numpy ["numpy"] numpy(check_stmt, check_expr, check_call, check_attribute);
            Optbinning ["optbinning"] optbinning(check_call);
            Optuna ["optuna"] optuna(check_call);
            OptunaIntegration ["optuna_integration", "optuna"] optuna_integration(check_call);
            Pandas ["pandas"] pandas(check_module, check_stmt, check_expr, check_call, check_attribute);
            Plotly ["plotly", "pandas"] plotly(check_call);
            Polars ["polars"] polars(check_call);
            Pymc ["pymc"] pymc(check_stmt, check_call, check_attribute);
            Pymoo ["pymoo"] pymoo(check_stmt, check_call, check_attribute);
            Python [] python(check_module, check_stmt, check_expr, check_call, check_attribute);
            QuantileForest ["quantile_forest"] quantile_forest(check_call);
            Scipy ["scipy"] scipy(check_stmt, check_expr, check_call, check_attribute);
            Shap ["shap"] shap(check_call);
            Skfolio ["skfolio"] skfolio(check_module, check_stmt, check_call);
            Sklearn ["sklearn", "xgboost", "lightgbm", "catboost"] sklearn(check_stmt, check_expr, check_call, check_attribute);
            Sklego ["sklego"] sklego(check_stmt, check_expr, check_call);
            Skore ["skore"] skore(check_call);
            Skrub ["skrub"] skrub(check_call);
            Tslearn ["tslearn"] tslearn(check_call);
            VennAbers ["venn_abers"] venn_abers(check_call);
            Xgboost ["xgboost"] xgboost(check_module, check_stmt, check_call);
            Xpx [] "xpx";
            Coreforecast ["coreforecast"] coreforecast(check_call);
            Hierarchicalforecast ["hierarchicalforecast"] hierarchicalforecast(check_call);
            Mlforecast ["mlforecast"] mlforecast(check_call);
            Statsforecast ["statsforecast"] statsforecast(check_call);
            Statsmodels ["statsmodels"] statsmodels(check_call, check_attribute);
            Utilsforecast ["utilsforecast"] utilsforecast(check_call);
            Optimize [] optimize(check_stmt);
            Asyncio ["asyncio"] asyncio(check_call);
            Aiohttp ["aiohttp"] aiohttp(check_stmt, check_call);
            Dask ["dask"] dask(check_call);
            Joblib ["joblib"] joblib(check_call);
            Numba ["numba"] numba(check_stmt);
            Multiprocessing ["multiprocessing"] multiprocessing(check_stmt, check_call);
        });
    };
    (@registry { $($pack:ident [$($root:literal),*] $($module:ident $hooks:tt)? $($name:literal)?;)* }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(u8)]
        pub enum Pack {
            $($pack,)*
        }

        impl Pack {
            pub const ALL: &'static [Self] = &[$(Self::$pack,)*];

            #[must_use]
            pub const fn meta(self) -> PackMeta {
                const PACK_META: &[PackMeta] = &[$({
                    let import_roots: &[&str] = &[$($root),*];
                    PackMeta {
                        name: $(stringify!($module))? $($name)?,
                        every_file: import_roots.is_empty(),
                        import_roots,
                    }
                },)*];
                PACK_META[self as usize]
            }
        }

        pub const PACK_RULES: &[&[&RuleMeta]] = &[$($($crate::rules::$module::RULES,)?)*];
        pub const PACK_UNEXERCISED_FIX_REASONS: &[&[(&str, &str)]] =
            &[$($($crate::rules::$module::UNEXERCISED_FIX_REASONS,)?)*];
        pub const PACK_FIX_SAFETY_OVERRIDES: &[&[(&str, FixSafety, &str)]] =
            &[$($($crate::rules::$module::FIX_SAFETY_OVERRIDES,)?)*];
    };
    (@rules $packs:tt) => {
        $crate::registry::define_packs!(@modules $packs);
        $crate::registry::define_packs!(@hook check_module, ModModule; $packs);
        $crate::registry::define_packs!(@hook check_stmt, Stmt; $packs);
        $crate::registry::define_packs!(@hook check_expr, Expr; $packs);
        $crate::registry::define_packs!(@hook check_call, ExprCall; $packs);
        $crate::registry::define_packs!(@hook check_attribute, ExprAttribute; $packs);
    };
    (@modules { $($pack:ident $roots:tt $($module:ident ($($hook:ident),+))? $($name:literal)?;)* }) => {
        $($(
            pub mod $module;
            const _: () = { $(let _ = $module::$hook;)+ };
        )?)*
    };
    (@hook $hook:ident, $node_ty:ident; { $($pack:ident $roots:tt $($module:ident ($($implemented:ident),+))? $($name:literal)?;)* }) => {
        pub fn $hook<'a>(checker: &mut $crate::checker::Checker<'a>, node: &'a ruff_python_ast::$node_ty) {
            $($($(
                $crate::registry::define_packs!(@dispatch $hook, $implemented, $pack, $module, checker, node);
            )+)?)*
        }
    };
    (@dispatch check_module, check_module, $($args:tt)*) => {
        $crate::registry::define_packs!(@call check_module, $($args)*);
    };
    (@dispatch check_stmt, check_stmt, $($args:tt)*) => {
        $crate::registry::define_packs!(@call check_stmt, $($args)*);
    };
    (@dispatch check_expr, check_expr, $($args:tt)*) => {
        $crate::registry::define_packs!(@call check_expr, $($args)*);
    };
    (@dispatch check_call, check_call, $($args:tt)*) => {
        $crate::registry::define_packs!(@call check_call, $($args)*);
    };
    (@dispatch check_attribute, check_attribute, $($args:tt)*) => {
        $crate::registry::define_packs!(@call check_attribute, $($args)*);
    };
    (@dispatch $hook:ident, $implemented:ident, $pack:ident, $module:ident, $checker:ident, $node:ident) => {};
    (@call $hook:ident, $pack:ident, $module:ident, $checker:ident, $node:ident) => {
        if $checker.is_pack_active($crate::registry::Pack::$pack) {
            $module::$hook($checker, $node);
        }
    };
}

pub(crate) use define_packs;

define_packs!(registry);

impl Serialize for Pack {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PackMeta {
    pub name: &'static str,
    pub every_file: bool,
    pub import_roots: &'static [&'static str],
}

impl Pack {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        self.meta().name
    }

    #[inline]
    const fn bit(self) -> u64 {
        1u64 << (self as u8)
    }
}

/// Compact O(1) bitset of library packs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PackSet(u64);

const _: () = assert!(Pack::ALL.len() <= 64, "PackSet must fit in a u64");

impl PackSet {
    #[inline]
    pub fn insert(&mut self, pack: Pack) {
        self.0 |= pack.bit();
    }

    #[inline]
    #[must_use]
    pub const fn contains(self, pack: Pack) -> bool {
        (self.0 & pack.bit()) != 0
    }

    #[inline]
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[inline]
    #[must_use]
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

impl Severity {
    /// Monotonic severity rank where higher values are more severe
    /// (`Hint = 0 < Info = 1 < Warning = 2 < Error = 3`).
    ///
    /// Prefer [`Self::meets`] over raw `<` / `>` comparisons because `Severity`'s
    /// derived `Ord` sorts `Error` first.
    #[inline]
    #[must_use]
    pub const fn rank(self) -> u8 {
        match self {
            Self::Hint => 0,
            Self::Info => 1,
            Self::Warning => 2,
            Self::Error => 3,
        }
    }

    /// Returns `true` when `self` is at least as severe as `minimum`.
    #[inline]
    #[must_use]
    pub const fn meets(self, minimum: Self) -> bool {
        self.rank() >= minimum.rank()
    }

    #[inline]
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
            Self::Hint => "hint",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FixSafety {
    Safe,
    Unsafe,
    Mixed,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuleMeta {
    pub id: &'static str,
    pub name: &'static str,
    pub pack: Pack,
    pub severity: Severity,
    pub fix_safety: FixSafety,
    pub summary: &'static str,
}

pub const META_RULES: &[&RuleMeta] = &[
    &crate::suppression::UNUSED_SUPPRESSION_RULE,
    &crate::suppression::INVALID_SUPPRESSION_RULE,
];

pub static ALL_RULES: LazyLock<Vec<&'static RuleMeta>> = LazyLock::new(|| {
    PACK_RULES
        .iter()
        .flat_map(|rules| rules.iter().copied())
        .collect()
});

#[must_use]
pub fn all_rules() -> &'static [&'static RuleMeta] {
    &ALL_RULES
}

/// Precompiled set of enabled rules and packs, built once per invocation.
#[derive(Debug, Clone)]
pub struct RuleSet {
    all_enabled: bool,
    enabled_ids: FxHashSet<&'static str>,
    enabled_packs: PackSet,
    meta_enabled: bool,
    ignored_meta_ids: FxHashSet<&'static str>,
}

impl Default for RuleSet {
    fn default() -> Self {
        let mut enabled_packs = PackSet::default();
        for &rule in ALL_RULES.iter() {
            enabled_packs.insert(rule.pack);
        }
        Self {
            all_enabled: true,
            enabled_ids: FxHashSet::default(),
            enabled_packs,
            meta_enabled: true,
            ignored_meta_ids: FxHashSet::default(),
        }
    }
}

impl RuleSet {
    /// Compile `--select` / `--ignore` selectors once, failing on any unknown selector.
    ///
    /// An empty `select` slice means "default rules" (for CLI invocations where `--select` was omitted).
    /// Use [`Self::from_optional_selectors`] when an explicit empty `select = []` must select zero rules.
    pub fn from_selectors(select: &[String], ignore: &[String]) -> Result<Self> {
        let select_opt = (!select.is_empty()).then_some(select);
        Self::from_optional_selectors(select_opt, ignore)
    }

    /// Compile optional `select` and `ignore` selectors once, failing on any unknown selector.
    ///
    /// `select = None` selects default rules; `select = Some(&[])` selects zero rules.
    pub fn from_optional_selectors(select: Option<&[String]>, ignore: &[String]) -> Result<Self> {
        if let Some(selected) = select {
            for selector in selected {
                if !is_known_selector(selector) {
                    bail!("unknown rule or pack selector `{selector}`");
                }
            }
        }
        for selector in ignore {
            if !is_known_selector(selector) {
                bail!("unknown rule or pack selector `{selector}`");
            }
        }

        if let Some([]) = select {
            return Ok(Self {
                all_enabled: false,
                enabled_ids: FxHashSet::default(),
                enabled_packs: PackSet::default(),
                meta_enabled: false,
                ignored_meta_ids: FxHashSet::default(),
            });
        }

        let mut enabled_ids = FxHashSet::default();
        let mut enabled_packs = PackSet::default();
        let all_enabled = select.is_none() && ignore.is_empty();

        for &rule in ALL_RULES.iter() {
            let selected =
                select.is_none_or(|selectors| selectors.iter().any(|s| matches_selector(rule, s)));
            let ignored = ignore.iter().any(|s| matches_selector(rule, s));
            if selected && !ignored {
                if !all_enabled {
                    enabled_ids.insert(rule.id);
                }
                enabled_packs.insert(rule.pack);
            }
        }

        let select_has_meta = select.is_some_and(|selectors| {
            selectors
                .iter()
                .any(|s| META_RULES.iter().any(|rule| matches_selector(rule, s)))
        });

        let mut ignored_meta_ids = FxHashSet::default();
        for &rule in META_RULES {
            let selected = !select_has_meta
                || select
                    .is_none_or(|selectors| selectors.iter().any(|s| matches_selector(rule, s)));
            let ignored = ignore.iter().any(|s| matches_selector(rule, s));
            if !selected || ignored {
                ignored_meta_ids.insert(rule.id);
            }
        }

        Ok(Self {
            all_enabled,
            enabled_ids,
            enabled_packs,
            meta_enabled: true,
            ignored_meta_ids,
        })
    }

    /// Return a copy of this [`RuleSet`] with additional already-validated selectors ignored.
    #[must_use]
    pub fn without_selectors(&self, ignore: &[&str]) -> Self {
        if ignore.is_empty() {
            return self.clone();
        }
        let mut enabled_ids = FxHashSet::default();
        let mut enabled_packs = PackSet::default();
        for &rule in ALL_RULES.iter() {
            if self.is_enabled(rule) && !ignore.iter().any(|s| matches_selector(rule, s)) {
                enabled_ids.insert(rule.id);
                enabled_packs.insert(rule.pack);
            }
        }
        let mut ignored_meta_ids = self.ignored_meta_ids.clone();
        for &rule in META_RULES {
            if ignore.iter().any(|s| matches_selector(rule, s)) {
                ignored_meta_ids.insert(rule.id);
            }
        }
        Self {
            all_enabled: false,
            enabled_ids,
            enabled_packs,
            meta_enabled: self.meta_enabled,
            ignored_meta_ids,
        }
    }

    #[inline]
    #[must_use]
    pub fn is_enabled(&self, rule: &RuleMeta) -> bool {
        self.is_id_enabled(rule.id)
    }

    #[inline]
    pub(crate) fn is_id_enabled(&self, id: &str) -> bool {
        self.all_enabled || self.enabled_ids.contains(id)
    }

    #[inline]
    #[must_use]
    pub fn is_meta_rule_enabled(&self, rule: &RuleMeta) -> bool {
        self.meta_enabled && !self.ignored_meta_ids.contains(rule.id)
    }

    #[inline]
    #[must_use]
    pub const fn enabled_packs(&self) -> PackSet {
        self.enabled_packs
    }

    /// Compute the active packs for a file given its non-relative top-level imported roots.
    #[must_use]
    pub fn active_packs(&self, imported_roots: &FxHashSet<&str>) -> PackSet {
        let mut active = PackSet::default();
        for &pack in Pack::ALL {
            if !self.enabled_packs.contains(pack) {
                continue;
            }
            let meta = pack.meta();
            if meta.every_file
                || meta
                    .import_roots
                    .iter()
                    .any(|root| imported_roots.contains(root))
            {
                active.insert(pack);
            }
        }
        active
    }
}

#[must_use]
pub fn is_known_selector(selector: &str) -> bool {
    Pack::ALL.iter().any(|p| p.as_str() == selector)
        || ALL_RULES
            .iter()
            .any(|rule| rule.id == selector || rule.name == selector)
        || META_RULES
            .iter()
            .any(|rule| rule.id == selector || rule.name == selector)
}

#[must_use]
pub fn matches_selector(rule: &RuleMeta, selector: &str) -> bool {
    selector == rule.id || selector == rule.name || selector == rule.pack.as_str()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_discriminants_and_serialization_are_canonical() {
        for (idx, &pack) in Pack::ALL.iter().enumerate() {
            assert_eq!(
                pack as usize, idx,
                "pack discriminant mismatch for {pack:?}"
            );
            assert_eq!(
                serde_json::to_string(&pack).expect("pack serializes"),
                format!("\"{}\"", pack.as_str()),
                "pack serialization must preserve exact pack name"
            );
        }
        assert_eq!(Pack::CategoryEncoders.as_str(), "category_encoders");
        assert!(Pack::Python.meta().every_file);
        assert!(Pack::Optimize.meta().every_file);
        assert!(Pack::Sklearn.meta().import_roots.contains(&"xgboost"));
        assert!(
            Pack::OptunaIntegration
                .meta()
                .import_roots
                .contains(&"optuna")
        );
        assert_eq!(Pack::ALL.len(), 49);
        assert_eq!(Pack::Xpx as u8, 35);
        assert_eq!(Pack::Coreforecast as u8, 36);
        assert_eq!(Pack::Hierarchicalforecast as u8, 37);
        assert_eq!(Pack::Mlforecast as u8, 38);
        assert_eq!(Pack::Statsforecast as u8, 39);
        assert_eq!(Pack::Statsmodels as u8, 40);
        assert_eq!(Pack::Utilsforecast as u8, 41);
        assert_eq!(Pack::Optimize as u8, 42);
        assert_eq!(Pack::Asyncio as u8, 43);
        assert_eq!(Pack::Aiohttp as u8, 44);
        assert_eq!(Pack::Dask as u8, 45);
        assert_eq!(Pack::Joblib as u8, 46);
        assert_eq!(Pack::Numba as u8, 47);
        assert_eq!(Pack::Multiprocessing as u8, 48);
        assert_eq!(Pack::Joblib.meta().import_roots, &["joblib"]);
        assert_eq!(Pack::Numba.meta().import_roots, &["numba"]);
    }

    #[test]
    fn registry_ids_are_unique_and_canonical() {
        let mut seen = FxHashSet::default();
        for rule in all_rules() {
            assert!(
                seen.insert(rule.id),
                "duplicate rule id in registry: {}",
                rule.id
            );
            assert_eq!(
                rule.id,
                format!("{}/{}", rule.pack.as_str(), rule.name),
                "rule id must match `<pack>/<name>`"
            );
        }
    }

    #[test]
    fn rejects_unknown_selector() {
        assert!(RuleSet::from_selectors(&["nonexistent-rule".to_string()], &[]).is_err());
        assert!(RuleSet::from_selectors(&[], &["no-such-pack".to_string()]).is_err());
    }

    #[test]
    fn severity_rank_and_meets_truth_table() {
        use Severity::{Error, Hint, Info, Warning};

        assert!(Hint.rank() < Info.rank());
        assert!(Info.rank() < Warning.rank());
        assert!(Warning.rank() < Error.rank());

        let cases = [
            // (candidate, minimum, expected)
            (Error, Error, true),
            (Error, Warning, true),
            (Error, Info, true),
            (Error, Hint, true),
            (Warning, Error, false),
            (Warning, Warning, true),
            (Warning, Info, true),
            (Warning, Hint, true),
            (Info, Error, false),
            (Info, Warning, false),
            (Info, Info, true),
            (Info, Hint, true),
            (Hint, Error, false),
            (Hint, Warning, false),
            (Hint, Info, false),
            (Hint, Hint, true),
        ];
        for (candidate, minimum, expected) in cases {
            assert_eq!(
                candidate.meets(minimum),
                expected,
                "{candidate:?}.meets({minimum:?}) should be {expected}"
            );
        }
    }
}
