use std::sync::LazyLock;

use anyhow::{Result, bail};
use rustc_hash::FxHashSet;
use serde::{Serialize, Serializer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Pack {
    Arch = 0,
    CategoryEncoders = 1,
    Cvxpy = 2,
    Dspy = 3,
    Effector = 4,
    FeatureEngineering = 5,
    FeatureEngine = 6,
    Fippy = 7,
    Glum = 8,
    Hamilton = 9,
    Interpret = 10,
    Lightgbm = 11,
    Linearmodels = 12,
    Mapie = 13,
    ModelDiagnostics = 14,
    Numpy = 15,
    Optbinning = 16,
    Optuna = 17,
    OptunaIntegration = 18,
    Pandas = 19,
    Plotly = 20,
    Polars = 21,
    Pymc = 22,
    Pymoo = 23,
    Python = 24,
    QuantileForest = 25,
    Scipy = 26,
    Shap = 27,
    Skfolio = 28,
    Sklearn = 29,
    Sklego = 30,
    Skore = 31,
    Skrub = 32,
    TimeSeries = 33,
    Tslearn = 34,
    VennAbers = 35,
    Xgboost = 36,
    Xpx = 37,
    Coreforecast = 38,
    Hierarchicalforecast = 39,
    Mlforecast = 40,
    Statsforecast = 41,
    Statsmodels = 42,
    Utilsforecast = 43,
    Optimize = 44,
}

impl Serialize for Pack {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PackMeta {
    pub name: &'static str,
    pub opt_in: bool,
    pub every_file: bool,
    pub import_roots: &'static [&'static str],
}

const PACK_META: [PackMeta; 45] = [
    PackMeta {
        name: "arch",
        opt_in: false,
        every_file: false,
        import_roots: &["arch"],
    },
    PackMeta {
        name: "category_encoders",
        opt_in: false,
        every_file: false,
        import_roots: &["category_encoders"],
    },
    PackMeta {
        name: "cvxpy",
        opt_in: false,
        every_file: false,
        import_roots: &["cvxpy"],
    },
    PackMeta {
        name: "dspy",
        opt_in: false,
        every_file: false,
        import_roots: &["dspy"],
    },
    PackMeta {
        name: "effector",
        opt_in: false,
        every_file: false,
        import_roots: &["effector"],
    },
    PackMeta {
        name: "feature-engineering",
        opt_in: true,
        every_file: true,
        import_roots: &[],
    },
    PackMeta {
        name: "feature_engine",
        opt_in: false,
        every_file: false,
        import_roots: &["feature_engine"],
    },
    PackMeta {
        name: "fippy",
        opt_in: false,
        every_file: false,
        import_roots: &["fippy"],
    },
    PackMeta {
        name: "glum",
        opt_in: false,
        every_file: false,
        import_roots: &["glum"],
    },
    PackMeta {
        name: "hamilton",
        opt_in: false,
        every_file: false,
        import_roots: &["hamilton"],
    },
    PackMeta {
        name: "interpret",
        opt_in: false,
        every_file: false,
        import_roots: &["interpret"],
    },
    PackMeta {
        name: "lightgbm",
        opt_in: false,
        every_file: false,
        import_roots: &["lightgbm"],
    },
    PackMeta {
        name: "linearmodels",
        opt_in: false,
        every_file: false,
        import_roots: &["linearmodels"],
    },
    PackMeta {
        name: "mapie",
        opt_in: false,
        every_file: false,
        import_roots: &["mapie"],
    },
    PackMeta {
        name: "model_diagnostics",
        opt_in: false,
        every_file: false,
        import_roots: &["model_diagnostics"],
    },
    PackMeta {
        name: "numpy",
        opt_in: false,
        every_file: false,
        import_roots: &["numpy"],
    },
    PackMeta {
        name: "optbinning",
        opt_in: false,
        every_file: false,
        import_roots: &["optbinning"],
    },
    PackMeta {
        name: "optuna",
        opt_in: false,
        every_file: false,
        import_roots: &["optuna"],
    },
    PackMeta {
        name: "optuna_integration",
        opt_in: false,
        every_file: false,
        import_roots: &["optuna_integration", "optuna"],
    },
    PackMeta {
        name: "pandas",
        opt_in: false,
        every_file: false,
        import_roots: &["pandas"],
    },
    PackMeta {
        name: "plotly",
        opt_in: false,
        every_file: false,
        import_roots: &["plotly", "pandas"],
    },
    PackMeta {
        name: "polars",
        opt_in: false,
        every_file: false,
        import_roots: &["polars"],
    },
    PackMeta {
        name: "pymc",
        opt_in: false,
        every_file: false,
        import_roots: &["pymc"],
    },
    PackMeta {
        name: "pymoo",
        opt_in: false,
        every_file: false,
        import_roots: &["pymoo"],
    },
    PackMeta {
        name: "python",
        opt_in: false,
        every_file: true,
        import_roots: &[],
    },
    PackMeta {
        name: "quantile_forest",
        opt_in: false,
        every_file: false,
        import_roots: &["quantile_forest"],
    },
    PackMeta {
        name: "scipy",
        opt_in: false,
        every_file: false,
        import_roots: &["scipy"],
    },
    PackMeta {
        name: "shap",
        opt_in: false,
        every_file: false,
        import_roots: &["shap"],
    },
    PackMeta {
        name: "skfolio",
        opt_in: false,
        every_file: false,
        import_roots: &["skfolio"],
    },
    PackMeta {
        name: "sklearn",
        opt_in: false,
        every_file: false,
        import_roots: &["sklearn", "xgboost", "lightgbm", "catboost"],
    },
    PackMeta {
        name: "sklego",
        opt_in: false,
        every_file: false,
        import_roots: &["sklego"],
    },
    PackMeta {
        name: "skore",
        opt_in: false,
        every_file: false,
        import_roots: &["skore"],
    },
    PackMeta {
        name: "skrub",
        opt_in: false,
        every_file: false,
        import_roots: &["skrub"],
    },
    PackMeta {
        name: "time-series",
        opt_in: true,
        every_file: false,
        import_roots: &[
            "pandas",
            "polars",
            "sklearn",
            "mlforecast",
            "statsforecast",
            "utilsforecast",
        ],
    },
    PackMeta {
        name: "tslearn",
        opt_in: false,
        every_file: false,
        import_roots: &["tslearn"],
    },
    PackMeta {
        name: "venn_abers",
        opt_in: false,
        every_file: false,
        import_roots: &["venn_abers"],
    },
    PackMeta {
        name: "xgboost",
        opt_in: false,
        every_file: false,
        import_roots: &["xgboost"],
    },
    PackMeta {
        name: "xpx",
        opt_in: false,
        every_file: true,
        import_roots: &[],
    },
    PackMeta {
        name: "coreforecast",
        opt_in: false,
        every_file: false,
        import_roots: &["coreforecast"],
    },
    PackMeta {
        name: "hierarchicalforecast",
        opt_in: false,
        every_file: false,
        import_roots: &["hierarchicalforecast"],
    },
    PackMeta {
        name: "mlforecast",
        opt_in: false,
        every_file: false,
        import_roots: &["mlforecast"],
    },
    PackMeta {
        name: "statsforecast",
        opt_in: false,
        every_file: false,
        import_roots: &["statsforecast"],
    },
    PackMeta {
        name: "statsmodels",
        opt_in: false,
        every_file: false,
        import_roots: &["statsmodels"],
    },
    PackMeta {
        name: "utilsforecast",
        opt_in: false,
        every_file: false,
        import_roots: &["utilsforecast"],
    },
    PackMeta {
        name: "optimize",
        opt_in: false,
        every_file: true,
        import_roots: &[],
    },
];

impl Pack {
    pub const ALL: &'static [Self] = &[
        Self::Arch,
        Self::CategoryEncoders,
        Self::Cvxpy,
        Self::Dspy,
        Self::Effector,
        Self::FeatureEngineering,
        Self::FeatureEngine,
        Self::Fippy,
        Self::Glum,
        Self::Hamilton,
        Self::Interpret,
        Self::Lightgbm,
        Self::Linearmodels,
        Self::Mapie,
        Self::ModelDiagnostics,
        Self::Numpy,
        Self::Optbinning,
        Self::Optuna,
        Self::OptunaIntegration,
        Self::Pandas,
        Self::Plotly,
        Self::Polars,
        Self::Pymc,
        Self::Pymoo,
        Self::Python,
        Self::QuantileForest,
        Self::Scipy,
        Self::Shap,
        Self::Skfolio,
        Self::Sklearn,
        Self::Sklego,
        Self::Skore,
        Self::Skrub,
        Self::TimeSeries,
        Self::Tslearn,
        Self::VennAbers,
        Self::Xgboost,
        Self::Xpx,
        Self::Coreforecast,
        Self::Hierarchicalforecast,
        Self::Mlforecast,
        Self::Statsforecast,
        Self::Statsmodels,
        Self::Utilsforecast,
        Self::Optimize,
    ];

    #[must_use]
    pub const fn meta(self) -> PackMeta {
        PACK_META[self as usize]
    }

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

const _: () = assert!(Pack::ALL.len() <= 64);
const _: () = assert!(Pack::ALL.len() == PACK_META.len());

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleTier {
    Pure,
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

pub const PACK_RULES: &[&[&RuleMeta]] = &[
    crate::rules::arch::RULES,
    crate::rules::category_encoders::RULES,
    crate::rules::cvxpy::RULES,
    crate::rules::dspy::RULES,
    crate::rules::effector::RULES,
    crate::rules::feature_engineering::RULES,
    crate::rules::feature_engine::RULES,
    crate::rules::fippy::RULES,
    crate::rules::glum::RULES,
    crate::rules::hamilton::RULES,
    crate::rules::interpret::RULES,
    crate::rules::lightgbm::RULES,
    crate::rules::linearmodels::RULES,
    crate::rules::mapie::RULES,
    crate::rules::model_diagnostics::RULES,
    crate::rules::numpy::RULES,
    crate::rules::optbinning::RULES,
    crate::rules::optuna::RULES,
    crate::rules::optuna_integration::RULES,
    crate::rules::pandas::RULES,
    crate::rules::plotly::RULES,
    crate::rules::polars::RULES,
    crate::rules::pymc::RULES,
    crate::rules::pymoo::RULES,
    crate::rules::python::RULES,
    crate::rules::quantile_forest::RULES,
    crate::rules::scipy::RULES,
    crate::rules::shap::RULES,
    crate::rules::skfolio::RULES,
    crate::rules::sklearn::RULES,
    crate::rules::sklego::RULES,
    crate::rules::skore::RULES,
    crate::rules::skrub::RULES,
    crate::rules::time_series::RULES,
    crate::rules::tslearn::RULES,
    crate::rules::venn_abers::RULES,
    crate::rules::xgboost::RULES,
    crate::rules::coreforecast::RULES,
    crate::rules::hierarchicalforecast::RULES,
    crate::rules::mlforecast::RULES,
    crate::rules::statsforecast::RULES,
    crate::rules::statsmodels::RULES,
    crate::rules::utilsforecast::RULES,
    crate::rules::optimize::RULES,
];

const _: () = assert!(PACK_RULES.len() + 1 == Pack::ALL.len());

pub const PACK_UNEXERCISED_FIX_REASONS: &[&[(&str, &str)]] = &[
    crate::rules::arch::UNEXERCISED_FIX_REASONS,
    crate::rules::category_encoders::UNEXERCISED_FIX_REASONS,
    crate::rules::cvxpy::UNEXERCISED_FIX_REASONS,
    crate::rules::dspy::UNEXERCISED_FIX_REASONS,
    crate::rules::effector::UNEXERCISED_FIX_REASONS,
    crate::rules::feature_engineering::UNEXERCISED_FIX_REASONS,
    crate::rules::feature_engine::UNEXERCISED_FIX_REASONS,
    crate::rules::fippy::UNEXERCISED_FIX_REASONS,
    crate::rules::glum::UNEXERCISED_FIX_REASONS,
    crate::rules::hamilton::UNEXERCISED_FIX_REASONS,
    crate::rules::interpret::UNEXERCISED_FIX_REASONS,
    crate::rules::lightgbm::UNEXERCISED_FIX_REASONS,
    crate::rules::linearmodels::UNEXERCISED_FIX_REASONS,
    crate::rules::mapie::UNEXERCISED_FIX_REASONS,
    crate::rules::model_diagnostics::UNEXERCISED_FIX_REASONS,
    crate::rules::numpy::UNEXERCISED_FIX_REASONS,
    crate::rules::optbinning::UNEXERCISED_FIX_REASONS,
    crate::rules::optuna::UNEXERCISED_FIX_REASONS,
    crate::rules::optuna_integration::UNEXERCISED_FIX_REASONS,
    crate::rules::pandas::UNEXERCISED_FIX_REASONS,
    crate::rules::plotly::UNEXERCISED_FIX_REASONS,
    crate::rules::polars::UNEXERCISED_FIX_REASONS,
    crate::rules::pymc::UNEXERCISED_FIX_REASONS,
    crate::rules::pymoo::UNEXERCISED_FIX_REASONS,
    crate::rules::python::UNEXERCISED_FIX_REASONS,
    crate::rules::quantile_forest::UNEXERCISED_FIX_REASONS,
    crate::rules::scipy::UNEXERCISED_FIX_REASONS,
    crate::rules::shap::UNEXERCISED_FIX_REASONS,
    crate::rules::skfolio::UNEXERCISED_FIX_REASONS,
    crate::rules::sklearn::UNEXERCISED_FIX_REASONS,
    crate::rules::sklego::UNEXERCISED_FIX_REASONS,
    crate::rules::skore::UNEXERCISED_FIX_REASONS,
    crate::rules::skrub::UNEXERCISED_FIX_REASONS,
    crate::rules::time_series::UNEXERCISED_FIX_REASONS,
    crate::rules::tslearn::UNEXERCISED_FIX_REASONS,
    crate::rules::venn_abers::UNEXERCISED_FIX_REASONS,
    crate::rules::xgboost::UNEXERCISED_FIX_REASONS,
    crate::rules::coreforecast::UNEXERCISED_FIX_REASONS,
    crate::rules::hierarchicalforecast::UNEXERCISED_FIX_REASONS,
    crate::rules::mlforecast::UNEXERCISED_FIX_REASONS,
    crate::rules::statsforecast::UNEXERCISED_FIX_REASONS,
    crate::rules::statsmodels::UNEXERCISED_FIX_REASONS,
    crate::rules::utilsforecast::UNEXERCISED_FIX_REASONS,
    crate::rules::optimize::UNEXERCISED_FIX_REASONS,
];

const _: () = assert!(PACK_UNEXERCISED_FIX_REASONS.len() + 1 == Pack::ALL.len());

pub const PACK_FIX_SAFETY_OVERRIDES: &[&[(&str, FixSafety, &str)]] = &[
    crate::rules::arch::FIX_SAFETY_OVERRIDES,
    crate::rules::category_encoders::FIX_SAFETY_OVERRIDES,
    crate::rules::cvxpy::FIX_SAFETY_OVERRIDES,
    crate::rules::dspy::FIX_SAFETY_OVERRIDES,
    crate::rules::effector::FIX_SAFETY_OVERRIDES,
    crate::rules::feature_engineering::FIX_SAFETY_OVERRIDES,
    crate::rules::feature_engine::FIX_SAFETY_OVERRIDES,
    crate::rules::fippy::FIX_SAFETY_OVERRIDES,
    crate::rules::glum::FIX_SAFETY_OVERRIDES,
    crate::rules::hamilton::FIX_SAFETY_OVERRIDES,
    crate::rules::interpret::FIX_SAFETY_OVERRIDES,
    crate::rules::lightgbm::FIX_SAFETY_OVERRIDES,
    crate::rules::linearmodels::FIX_SAFETY_OVERRIDES,
    crate::rules::mapie::FIX_SAFETY_OVERRIDES,
    crate::rules::model_diagnostics::FIX_SAFETY_OVERRIDES,
    crate::rules::numpy::FIX_SAFETY_OVERRIDES,
    crate::rules::optbinning::FIX_SAFETY_OVERRIDES,
    crate::rules::optuna::FIX_SAFETY_OVERRIDES,
    crate::rules::optuna_integration::FIX_SAFETY_OVERRIDES,
    crate::rules::pandas::FIX_SAFETY_OVERRIDES,
    crate::rules::plotly::FIX_SAFETY_OVERRIDES,
    crate::rules::polars::FIX_SAFETY_OVERRIDES,
    crate::rules::pymc::FIX_SAFETY_OVERRIDES,
    crate::rules::pymoo::FIX_SAFETY_OVERRIDES,
    crate::rules::python::FIX_SAFETY_OVERRIDES,
    crate::rules::quantile_forest::FIX_SAFETY_OVERRIDES,
    crate::rules::scipy::FIX_SAFETY_OVERRIDES,
    crate::rules::shap::FIX_SAFETY_OVERRIDES,
    crate::rules::skfolio::FIX_SAFETY_OVERRIDES,
    crate::rules::sklearn::FIX_SAFETY_OVERRIDES,
    crate::rules::sklego::FIX_SAFETY_OVERRIDES,
    crate::rules::skore::FIX_SAFETY_OVERRIDES,
    crate::rules::skrub::FIX_SAFETY_OVERRIDES,
    crate::rules::time_series::FIX_SAFETY_OVERRIDES,
    crate::rules::tslearn::FIX_SAFETY_OVERRIDES,
    crate::rules::venn_abers::FIX_SAFETY_OVERRIDES,
    crate::rules::xgboost::FIX_SAFETY_OVERRIDES,
    crate::rules::coreforecast::FIX_SAFETY_OVERRIDES,
    crate::rules::hierarchicalforecast::FIX_SAFETY_OVERRIDES,
    crate::rules::mlforecast::FIX_SAFETY_OVERRIDES,
    crate::rules::statsforecast::FIX_SAFETY_OVERRIDES,
    crate::rules::statsmodels::FIX_SAFETY_OVERRIDES,
    crate::rules::utilsforecast::FIX_SAFETY_OVERRIDES,
    crate::rules::optimize::FIX_SAFETY_OVERRIDES,
];

pub const META_RULES: &[&RuleMeta] = &[
    &crate::suppression::UNUSED_SUPPRESSION_RULE,
    &crate::suppression::INVALID_SUPPRESSION_RULE,
];

const _: () = assert!(PACK_FIX_SAFETY_OVERRIDES.len() + 1 == Pack::ALL.len());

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
    workflow_candidates: PackSet,
    meta_enabled: bool,
    ignored_meta_ids: FxHashSet<&'static str>,
}

impl Default for RuleSet {
    fn default() -> Self {
        let mut enabled_packs = PackSet::default();
        let mut workflow_candidates = PackSet::default();
        for &rule in ALL_RULES.iter() {
            if rule.pack.meta().opt_in {
                workflow_candidates.insert(rule.pack);
            } else {
                enabled_packs.insert(rule.pack);
            }
        }
        Self {
            all_enabled: true,
            enabled_ids: FxHashSet::default(),
            enabled_packs,
            workflow_candidates,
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
                workflow_candidates: PackSet::default(),
                meta_enabled: false,
                ignored_meta_ids: FxHashSet::default(),
            });
        }

        let mut enabled_ids = FxHashSet::default();
        let mut enabled_packs = PackSet::default();
        let mut workflow_candidates = PackSet::default();
        let all_enabled = select.is_none() && ignore.is_empty();

        for &rule in ALL_RULES.iter() {
            let selected =
                select.is_none_or(|selectors| selectors.iter().any(|s| matches_selector(rule, s)));
            let ignored = ignore.iter().any(|s| matches_selector(rule, s));
            if selected && !ignored {
                if !all_enabled {
                    enabled_ids.insert(rule.id);
                }
                if select.is_none() && rule.pack.meta().opt_in {
                    workflow_candidates.insert(rule.pack);
                    continue;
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
            workflow_candidates,
            meta_enabled: true,
            ignored_meta_ids,
        })
    }

    pub(crate) fn with_workflow(&self, packs: PackSet) -> Option<Self> {
        let activate = packs.intersection(self.workflow_candidates);
        if activate.is_empty() {
            return None;
        }
        let mut rules = self.clone();
        rules.enabled_packs.0 |= activate.0;
        Some(rules)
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
            workflow_candidates: PackSet::default(),
            enabled_ids,
            enabled_packs,
            meta_enabled: self.meta_enabled,
            ignored_meta_ids,
        }
    }

    #[inline]
    #[must_use]
    pub fn is_enabled(&self, rule: &RuleMeta) -> bool {
        if rule.pack.meta().opt_in && !self.enabled_packs.contains(rule.pack) {
            return false;
        }
        if !self.all_enabled {
            return self.enabled_ids.contains(rule.id);
        }
        true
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
        assert_eq!(Pack::FeatureEngineering.as_str(), "feature-engineering");
        assert_eq!(Pack::TimeSeries.as_str(), "time-series");
        assert!(Pack::Python.meta().every_file);
        assert!(Pack::Optimize.meta().every_file);
        assert!(Pack::Sklearn.meta().import_roots.contains(&"xgboost"));
        assert!(
            Pack::OptunaIntegration
                .meta()
                .import_roots
                .contains(&"optuna")
        );
        assert_eq!(Pack::ALL.len(), 45);
        assert_eq!(Pack::Xpx as u8, 37);
        assert_eq!(Pack::Coreforecast as u8, 38);
        assert_eq!(Pack::Hierarchicalforecast as u8, 39);
        assert_eq!(Pack::Mlforecast as u8, 40);
        assert_eq!(Pack::Statsforecast as u8, 41);
        assert_eq!(Pack::Statsmodels as u8, 42);
        assert_eq!(Pack::Utilsforecast as u8, 43);
        assert_eq!(Pack::Optimize as u8, 44);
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
