use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::{append_keyword, is_option, keyword_value};
use crate::rules::linearmodels::{expected_to_raise, first_keyword, has_unpacking, is_model};

pub static RULE: RuleMeta = RuleMeta {
    id: "linearmodels/cov-option-without-cov-type",
    name: "cov-option-without-cov-type",
    pack: Pack::Linearmodels,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Name the covariance that a covariance option belongs to.",
};

const MODELS: &[&str] = &[
    "PanelOLS",
    "PooledOLS",
    "RandomEffects",
    "BetweenOLS",
    "FirstDifferenceOLS",
    "OLS",
    "IV2SLS",
    "IVLIML",
    "IVGMM",
    "IVGMMCUE",
    "IVJIVE",
    "AbsorbingLS",
    "SUR",
    "IV3SLS",
    "IVSystemGMM",
];
const FACTOR_MODELS: &[&str] = &[
    "TradedFactorModel",
    "LinearFactorModel",
    "LinearFactorModelGMM",
];

/// A covariance that has options of its own, and what to say when a call gives them without it.
struct Covariance {
    name: &'static str,
    /// The other names that `cov_type` can hold.
    others: &'static [&'static str],
    without_cov_type: fn(&str) -> String,
    with_other: fn(&str) -> String,
}

const CLUSTERED: Covariance = Covariance {
    name: "clustered",
    others: &[
        "unadjusted",
        "homoskedastic",
        "conventional",
        "robust",
        "heteroskedastic",
        "kernel",
        "driscoll-kraay",
        "dk",
        "ac",
        "autocorrelated",
        "hac",
        "homo",
        "hccm",
    ],
    without_cov_type: |option| {
        format!(
            "{option} belongs to cov_type=\"clustered\", and this fit call asks for another covariance, so linearmodels raises an error instead of clustering. Add cov_type=\"clustered\"."
        )
    },
    with_other: |option| {
        format!(
            "{option} belongs to cov_type=\"clustered\", and this fit call asks for another covariance, so linearmodels raises an error instead of clustering. Write cov_type=\"clustered\" in place of the other cov_type, or take {option} out."
        )
    },
};

const NOT_KERNEL: &[&str] = &[
    "unadjusted",
    "homoskedastic",
    "conventional",
    "robust",
    "heteroskedastic",
    "clustered",
    "one-way",
    "homo",
    "hccm",
];

const KERNEL: Covariance = Covariance {
    name: "kernel",
    others: NOT_KERNEL,
    without_cov_type: |option| {
        format!(
            "{option} belongs to cov_type=\"kernel\", and this fit call asks for another covariance, so linearmodels raises an error. Add cov_type=\"kernel\"."
        )
    },
    with_other: |option| {
        format!(
            "{option} belongs to cov_type=\"kernel\", and this fit call asks for another covariance, so linearmodels raises an error. Write cov_type=\"kernel\" in place of the other cov_type, or take {option} out."
        )
    },
};

const KERNEL_OF_FAMA_MACBETH: Covariance = Covariance {
    name: "kernel",
    others: NOT_KERNEL,
    without_cov_type: |option| {
        format!(
            "In linearmodels, FamaMacBeth reads {option} only with cov_type=\"kernel\", and without it the keyword does nothing. The standard error on the wage panel was 0.2037 with and without bandwidth=3, against 0.3002 with cov_type=\"kernel\", bandwidth=3. Add cov_type=\"kernel\"."
        )
    },
    with_other: |option| {
        format!(
            "In linearmodels, FamaMacBeth reads {option} only with cov_type=\"kernel\", and without it the keyword does nothing. The standard error on the wage panel was 0.2037 with and without bandwidth=3, against 0.3002 with cov_type=\"kernel\", bandwidth=3. Write cov_type=\"kernel\" in place of the other cov_type, or take {option} out."
        )
    },
};

const KERNEL_OF_FACTOR_MODELS: Covariance = Covariance {
    name: "kernel",
    others: &["robust", "heteroskedastic"],
    without_cov_type: |option| {
        format!(
            "{option} belongs to cov_type=\"kernel\" on a factor model. Without that cov_type, linearmodels 7.1 raises ValueError and 7.0 ignored the keyword and returned the robust standard errors. Add cov_type=\"kernel\"."
        )
    },
    with_other: |option| {
        format!(
            "{option} belongs to cov_type=\"kernel\" on a factor model. Without that cov_type, linearmodels 7.1 raises ValueError and 7.0 ignored the keyword and returned the robust standard errors. Write cov_type=\"kernel\" in place of the other cov_type, or take {option} out."
        )
    },
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, model: &'a Expr) {
    let cluster_option = first_keyword(call, &["cluster_entity", "cluster_time", "clusters"]);
    let kernel_option = first_keyword(call, &["bandwidth", "kernel"]);
    if (cluster_option.is_none() && kernel_option.is_none())
        || has_unpacking(&call.arguments)
        || !checker.is_rule_enabled(&RULE)
    {
        return;
    }
    // One `cov_type` cannot serve the options of both covariances.
    let can_fix = cluster_option.is_none() || kernel_option.is_none();
    let kernel = if is_model(checker, model, MODELS) {
        if expected_to_raise(checker) {
            return;
        }
        if let Some(option) = cluster_option {
            check_option(checker, call, option, &CLUSTERED, can_fix);
        }
        &KERNEL
    } else if !call.arguments.args.is_empty() {
        // `FamaMacBeth` takes `cov_type` as its first positional argument.
        return;
    } else if is_model(checker, model, &["FamaMacBeth"]) {
        &KERNEL_OF_FAMA_MACBETH
    } else if is_model(checker, model, FACTOR_MODELS) && !expected_to_raise(checker) {
        &KERNEL_OF_FACTOR_MODELS
    } else {
        return;
    };
    if let Some(option) = kernel_option {
        check_option(checker, call, option, kernel, can_fix);
    }
}

fn check_option(
    checker: &mut Checker<'_>,
    call: &ExprCall,
    option: &str,
    covariance: &Covariance,
    can_fix: bool,
) {
    match keyword_value(call, "cov_type") {
        None => {
            let keyword = format!("cov_type=\"{}\"", covariance.name);
            let fix = can_fix
                .then(|| append_keyword(checker, &call.arguments, &keyword))
                .flatten()
                .map(Fix::unsafe_edit);
            let message = (covariance.without_cov_type)(option);
            checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
        }
        Some(cov_type) if is_option(cov_type, covariance.others) => {
            checker.report(&RULE, call.range(), (covariance.with_other)(option));
        }
        Some(_) => {}
    }
}
