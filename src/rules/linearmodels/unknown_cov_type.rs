use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Keyword};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::{has_keyword_unpacking, is_option};
use crate::rules::linearmodels::{FACTOR_MODELS, PANEL_MODELS, expected_to_raise, is_model};
use crate::rules::pandas::has_comment;

pub static RULE: RuleMeta = RuleMeta {
    id: "linearmodels/unknown-cov-type",
    name: "unknown-cov-type",
    pack: Pack::Linearmodels,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Give fit a covariance that the linearmodels model has.",
};

/// Models that take the same names for `cov_type`.
struct Family {
    models: &'static [&'static str],
    names: &'static [&'static str],
    /// The start of the message, which says what the models take.
    takes: &'static str,
    /// The end of the message, about the names of statsmodels.
    statsmodels: &'static str,
}

const STATSMODELS_NAMES: &str = "The statsmodels names, such as \"HC1\", \"HAC\", \"cluster\" and \"nonrobust\", are not among them.";
const STATSMODELS_NAMES_WITHOUT_HAC: &str =
    "The statsmodels names, such as \"HC1\", \"cluster\" and \"nonrobust\", are not among them.";

const FAMILIES: &[Family] = &[
    Family {
        models: PANEL_MODELS,
        names: &[
            "ac",
            "autocorrelated",
            "clustered",
            "conventional",
            "dk",
            "driscoll-kraay",
            "heteroskedastic",
            "homoskedastic",
            "kernel",
            "robust",
            "unadjusted",
        ],
        takes: "In linearmodels, PanelOLS, PooledOLS, RandomEffects and FirstDifferenceOLS take \"unadjusted\", \"robust\", \"clustered\", \"kernel\" and \"ac\"",
        statsmodels: STATSMODELS_NAMES,
    },
    Family {
        models: &["BetweenOLS"],
        names: &[
            "clustered",
            "conventional",
            "heteroskedastic",
            "homoskedastic",
            "robust",
            "unadjusted",
        ],
        takes: "In linearmodels, BetweenOLS takes \"unadjusted\", \"robust\" and \"clustered\", and has no kernel covariance, since its rows are the entities",
        statsmodels: STATSMODELS_NAMES,
    },
    Family {
        models: &["FamaMacBeth"],
        names: &[
            "heteroskedastic",
            "homoskedastic",
            "kernel",
            "robust",
            "unadjusted",
        ],
        takes: "In linearmodels, FamaMacBeth takes \"unadjusted\", \"robust\" and \"kernel\", and has no clustered covariance",
        statsmodels: STATSMODELS_NAMES,
    },
    Family {
        models: LEAST_SQUARES_MODELS,
        names: &[
            "HeteroskedasticCovariance",
            "HomoskedasticCovariance",
            "KernelCovariance",
            "OneWayClusteredCovariance",
            "clustered",
            "hccm",
            "heteroskedastic",
            "homo",
            "homoskedastic",
            "kernel",
            "one-way",
            "robust",
            "unadjusted",
        ],
        takes: "In linearmodels, OLS, IV2SLS, IVLIML and AbsorbingLS take \"unadjusted\", \"robust\", \"kernel\" and \"clustered\"",
        statsmodels: "For the statsmodels names, \"HC0\" is \"robust\", \"HC1\" is \"robust\" with debiased=True, \"nonrobust\" is \"unadjusted\" with debiased=True, \"cluster\" is \"clustered\" with clusters= and debiased=True, and \"kernel\" uses a HAC estimator with different bandwidth defaults.",
    },
    Family {
        models: &["IVGMM", "IVGMMCUE", "IVJIVE"],
        names: &[
            "clustered",
            "heteroskedastic",
            "homoskedastic",
            "kernel",
            "robust",
            "unadjusted",
        ],
        takes: "In linearmodels, IVGMM, IVGMMCUE and IVJIVE take \"unadjusted\", \"robust\", \"kernel\" and \"clustered\"",
        statsmodels: STATSMODELS_NAMES,
    },
    Family {
        models: &["SUR", "IV3SLS"],
        names: &[
            "clustered",
            "hac",
            "heteroskedastic",
            "homoskedastic",
            "kernel",
            "robust",
            "unadjusted",
        ],
        takes: "In linearmodels, SUR and IV3SLS take \"unadjusted\", \"robust\", \"kernel\" and \"clustered\"",
        statsmodels: STATSMODELS_NAMES_WITHOUT_HAC,
    },
    Family {
        models: &["IVSystemGMM"],
        names: &[
            "hac",
            "heteroskedastic",
            "homoskedastic",
            "kernel",
            "robust",
            "unadjusted",
        ],
        takes: "In linearmodels, IVSystemGMM takes \"unadjusted\", \"robust\" and \"kernel\", and has no clustered covariance",
        statsmodels: STATSMODELS_NAMES_WITHOUT_HAC,
    },
    Family {
        models: FACTOR_MODELS,
        names: &["heteroskedastic", "kernel", "robust"],
        takes: "The linearmodels factor models take \"robust\" and \"kernel\", and have no unadjusted and no clustered covariance",
        statsmodels: STATSMODELS_NAMES,
    },
];

/// The models on which each name of statsmodels has a known equal.
const LEAST_SQUARES_MODELS: &[&str] = &["OLS", "IV2SLS", "IVLIML", "AbsorbingLS"];

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, model: &'a Expr) {
    let Some(keyword) = call.arguments.find_keyword("cov_type") else {
        return;
    };
    if !keyword.value.is_string_literal_expr() || !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(family) = FAMILIES.iter().find(|family| {
        !is_option(&keyword.value, family.names) && is_model(checker, model, family.models)
    }) else {
        return;
    };
    if expected_to_raise(checker) {
        return;
    }
    let message = format!(
        "{}, so cov_type={} raises an error at fit. {}",
        family.takes,
        checker.slice(&keyword.value),
        family.statsmodels
    );
    let fix = (family.models == LEAST_SQUARES_MODELS)
        .then(|| translate_statsmodels_name(checker, call, keyword))
        .flatten();
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

/// Write the linearmodels options that give the covariance of a statsmodels name.
fn translate_statsmodels_name(
    checker: &Checker<'_>,
    call: &ExprCall,
    keyword: &Keyword,
) -> Option<Fix> {
    // `**options` can hold `debiased` too; avoid injecting double quotes into pre-3.12 f-strings.
    if call.arguments.find_keyword("debiased").is_some()
        || has_keyword_unpacking(&call.arguments)
        || has_comment(checker, keyword.range())
        || checker
            .semantic()
            .current_expressions()
            .any(Expr::is_f_string_expr)
    {
        return None;
    }
    let options = if is_option(&keyword.value, &["HC0"]) {
        "cov_type=\"robust\""
    } else if is_option(&keyword.value, &["HC1"]) {
        "cov_type=\"robust\", debiased=True"
    } else if is_option(&keyword.value, &["nonrobust"]) {
        "cov_type=\"unadjusted\", debiased=True"
    } else {
        return None;
    };
    Some(Fix::unsafe_edit(Edit::range_replacement(
        options.to_string(),
        keyword.range(),
    )))
}
