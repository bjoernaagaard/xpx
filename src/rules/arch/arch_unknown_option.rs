use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::{
    BOOTSTRAPS, Callee, is_arch_model, is_arch_model_or_result, is_arch_result, is_instance_of,
};
use crate::rules::{in_raises_context, is_option};

pub static RULE: RuleMeta = RuleMeta {
    id: "arch/arch-unknown-option",
    name: "arch-unknown-option",
    pack: Pack::Arch,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use a string that the `arch` option accepts.",
};

/// The object that a method has to be called on.
#[derive(Clone, Copy)]
enum Receiver {
    /// No receiver: a class or function that is imported from `arch`.
    Import,
    Model,
    Result,
    ModelOrResult,
    Bootstrap,
}

/// The values that arch 9.0.0 accepts for one option, in any case.
struct StringOption {
    receiver: Receiver,
    callees: &'static [&'static str],
    keyword: &'static str,
    accepted: &'static [&'static str],
    /// `$C` stands for the callee and `$V` for the value.
    message: &'static str,
}

const NC_MESSAGE: &str = "$C takes trend \"n\" for no deterministic term, and \"nc\" is the name statsmodels uses. arch 9.0.0 raises ValueError for $V. Write \"n\".";

static OPTIONS: &[StringOption] = &[
    StringOption {
        receiver: Receiver::Import,
        callees: &["arch_model"],
        keyword: "mean",
        accepted: &["zero", "constant", "harx", "har", "ar", "arx", "ls"],
        message: "arch_model takes mean \"zero\", \"constant\", \"harx\", \"har\", \"ar\", \"arx\" or \"ls\", in any case. arch 9.0.0 raises ValueError for $V. Build another mean model from its class, such as MAMean.",
    },
    StringOption {
        receiver: Receiver::Import,
        callees: &["arch_model"],
        keyword: "vol",
        accepted: &[
            "arch", "figarch", "fiaparch", "aparch", "garch", "harch", "constant", "egarch",
            "ngarch",
        ],
        message: "arch_model takes vol \"arch\", \"figarch\", \"fiaparch\", \"aparch\", \"garch\", \"harch\", \"constant\", \"egarch\" or \"ngarch\", in any case. arch 9.0.0 raises ValueError for $V. A GJR-GARCH is vol=\"garch\" with o=1, and a TARCH is that with power=1.0.",
    },
    StringOption {
        receiver: Receiver::Import,
        callees: &["arch_model"],
        keyword: "dist",
        accepted: &[
            "normal",
            "gaussian",
            "studentst",
            "t",
            "skewstudent",
            "skewt",
            "ged",
            "generalized error",
        ],
        message: "arch_model takes dist \"normal\", \"gaussian\", \"studentst\", \"t\", \"skewstudent\", \"skewt\", \"ged\" or \"generalized error\", in any case. arch 9.0.0 raises ValueError for $V.",
    },
    StringOption {
        receiver: Receiver::Import,
        callees: &[
            "ADF",
            "engle_granger",
            "phillips_ouliaris",
            "DynamicOLS",
            "FullyModifiedOLS",
            "CanonicalCointegratingReg",
        ],
        keyword: "trend",
        accepted: &["n", "c", "ct", "ctt"],
        message: "$C takes trend \"n\", \"c\", \"ct\" or \"ctt\", in any case. arch 9.0.0 raises ValueError for $V.",
    },
    StringOption {
        receiver: Receiver::Import,
        callees: &["DFGLS", "KPSS"],
        keyword: "trend",
        accepted: &["c", "ct"],
        message: "$C takes trend \"c\" or \"ct\", in any case. arch 9.0.0 raises ValueError for $V.",
    },
    StringOption {
        receiver: Receiver::Import,
        callees: &["PhillipsPerron"],
        keyword: "trend",
        accepted: &["n", "c", "ct"],
        message: "$C takes trend \"n\", \"c\" or \"ct\", in any case. arch 9.0.0 raises ValueError for $V.",
    },
    StringOption {
        receiver: Receiver::Import,
        callees: &["VarianceRatio"],
        keyword: "trend",
        accepted: &["n", "c"],
        message: "$C takes trend \"n\" or \"c\", in any case. arch 9.0.0 raises ValueError for $V.",
    },
    StringOption {
        receiver: Receiver::Import,
        callees: &["ZivotAndrews"],
        keyword: "trend",
        accepted: &["c", "t", "ct"],
        message: "$C takes trend \"c\", \"t\" or \"ct\", in any case. arch 9.0.0 raises ValueError for $V.",
    },
    StringOption {
        receiver: Receiver::Import,
        callees: &["ADF", "DFGLS", "ZivotAndrews", "engle_granger"],
        keyword: "method",
        accepted: &["aic", "bic", "t-stat", "maic", "t", "tstat"],
        message: "$C takes method \"aic\", \"bic\", \"t-stat\", \"maic\", \"t\" or \"tstat\", in any case. arch 9.0.0 raises ValueError for $V.",
    },
    StringOption {
        receiver: Receiver::Import,
        callees: &["DynamicOLS"],
        keyword: "method",
        accepted: &["aic", "bic", "hqic"],
        message: "$C takes method \"aic\", \"bic\" or \"hqic\", in any case. arch 9.0.0 raises ValueError for $V.",
    },
    StringOption {
        receiver: Receiver::Import,
        callees: &["PhillipsPerron"],
        keyword: "test_type",
        accepted: &["tau", "rho"],
        message: "PhillipsPerron takes test_type \"tau\" or \"rho\", in any case. arch 9.0.0 raises ValueError for $V. arch 8.0.0 raised nothing, and test_type=\"z\" gave the \"tau\" statistic there.",
    },
    StringOption {
        receiver: Receiver::Import,
        callees: &["phillips_ouliaris"],
        keyword: "test_type",
        accepted: &["za", "zt", "pu", "pz"],
        message: "phillips_ouliaris takes test_type \"za\", \"zt\", \"pu\" or \"pz\", in any case. arch 9.0.0 raises ValueError for $V.",
    },
    StringOption {
        receiver: Receiver::Import,
        callees: &["auto_bandwidth"],
        keyword: "kernel",
        accepted: &[
            "ba", "bartlett", "nw", "pa", "parzen", "gallant", "qs", "andrews",
        ],
        message: "auto_bandwidth takes kernel \"ba\", \"bartlett\", \"nw\", \"pa\", \"parzen\", \"gallant\", \"qs\" or \"andrews\", in any case. arch 9.0.0 raises ValueError for $V.",
    },
    StringOption {
        receiver: Receiver::Import,
        callees: &["MCS"],
        keyword: "method",
        accepted: &["r", "max"],
        message: "MCS takes method \"r\" or \"max\", in any case. arch 9.0.0 raises ValueError for $V. arch 8.0.0 raised nothing, and method=\"range\" gave the p-values of \"max\" there.",
    },
    StringOption {
        receiver: Receiver::Import,
        callees: &["SPA", "StepM", "MCS", "RealityCheck"],
        keyword: "bootstrap",
        accepted: &[
            "circular",
            "cbb",
            "stationary",
            "sb",
            "moving_block",
            "mbb",
            "moving block",
        ],
        message: "$C takes bootstrap \"circular\", \"cbb\", \"stationary\", \"sb\", \"moving_block\" or \"mbb\", in any case, and a space is read as an underscore. arch 9.0.0 raises ValueError for $V.",
    },
    StringOption {
        receiver: Receiver::Model,
        callees: &["fit"],
        keyword: "cov_type",
        accepted: &["robust", "classic"],
        message: "fit takes cov_type \"robust\" or \"classic\", in any case. arch 9.0.0 raises ValueError for $V. arch 8.0.0 raised nothing, and cov_type=\"mle\" gave the standard errors of \"classic\" there.",
    },
    StringOption {
        receiver: Receiver::Model,
        callees: &["fit"],
        keyword: "disp",
        accepted: &["off", "final"],
        message: "fit takes disp \"off\" or \"final\", in any case. arch 9.0.0 raises ValueError for $V.",
    },
    StringOption {
        receiver: Receiver::ModelOrResult,
        callees: &["forecast"],
        keyword: "method",
        accepted: &["analytic", "simulation", "bootstrap"],
        message: "forecast takes method \"analytic\", \"simulation\" or \"bootstrap\", in any case. arch 9.0.0 raises ValueError for $V.",
    },
    StringOption {
        receiver: Receiver::ModelOrResult,
        callees: &["forecast"],
        keyword: "align",
        accepted: &["origin", "target", "horizon"],
        message: "forecast takes align \"origin\", \"target\" or \"horizon\", in any case. arch 9.0.0 raises ValueError for $V.",
    },
    StringOption {
        receiver: Receiver::Result,
        callees: &["hedgehog_plot"],
        keyword: "plot_type",
        accepted: &["volatility", "mean"],
        message: "hedgehog_plot takes plot_type \"volatility\" or \"mean\", in any case. arch 9.0.0 raises ValueError for $V. arch 8.0.0 raised nothing for another value.",
    },
    StringOption {
        receiver: Receiver::Result,
        callees: &["hedgehog_plot"],
        keyword: "method",
        accepted: &["analytic", "simulation", "bootstrap"],
        message: "hedgehog_plot takes method \"analytic\", \"simulation\" or \"bootstrap\", in any case. arch 9.0.0 raises ValueError for $V.",
    },
    StringOption {
        receiver: Receiver::Bootstrap,
        callees: &["conf_int"],
        keyword: "method",
        accepted: &[
            "basic",
            "percentile",
            "studentized",
            "norm",
            "var",
            "cov",
            "bc",
            "debiased",
            "bias-corrected",
            "bca",
        ],
        message: "conf_int takes method \"basic\", \"percentile\", \"studentized\", \"norm\", \"var\", \"cov\", \"bc\", \"debiased\", \"bias-corrected\" or \"bca\", in any case. arch 9.0.0 raises ValueError for $V.",
    },
    StringOption {
        receiver: Receiver::Bootstrap,
        callees: &["conf_int"],
        keyword: "tail",
        accepted: &["two", "lower", "upper"],
        message: "conf_int takes tail \"two\", \"lower\" or \"upper\", in any case. arch 9.0.0 raises ValueError for $V.",
    },
];

pub(super) fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, callee: Callee<'a>) {
    if call.arguments.keywords.is_empty() || !checker.is_rule_enabled(&RULE) {
        return;
    }
    let (Callee::Arch(name) | Callee::Method { name, .. }) = callee;
    for option in OPTIONS {
        if option.callees.contains(&name)
            && let Some(keyword) = call.arguments.find_keyword(option.keyword)
            && matches!(keyword.value, Expr::StringLiteral(_))
            && !is_option(&keyword.value, option.accepted)
            && is_called_on(checker, callee, option.receiver)
            && !in_raises_context(checker)
        {
            report(checker, call, &keyword.value, option);
        }
    }
}

fn is_called_on<'a>(checker: &Checker<'a>, callee: Callee<'a>, expected: Receiver) -> bool {
    let Callee::Method { receiver, .. } = callee else {
        return matches!(expected, Receiver::Import);
    };
    match expected {
        Receiver::Import => false,
        Receiver::Model => is_arch_model(checker, receiver),
        Receiver::Result => is_arch_result(checker, receiver),
        Receiver::ModelOrResult => is_arch_model_or_result(checker, receiver),
        Receiver::Bootstrap => is_instance_of(checker, receiver, BOOTSTRAPS),
    }
}

fn report(checker: &mut Checker<'_>, call: &ExprCall, value: &Expr, option: &StringOption) {
    // Only `"nc"` where `"n"` exists shows which option was meant.
    let is_statsmodels_name =
        option.keyword == "trend" && option.accepted.contains(&"n") && is_option(value, &["nc"]);
    let (template, fix) = if is_statsmodels_name {
        (NC_MESSAGE, no_constant_fix(value))
    } else {
        (option.message, None)
    };
    let message = template
        .replace("$C", checker.slice(&*call.func))
        .replace("$V", checker.slice(value));
    checker.report_full(&RULE, RULE.severity, value.range(), message, fix);
}

fn no_constant_fix(value: &Expr) -> Option<Fix> {
    let Expr::StringLiteral(string) = value else {
        return None;
    };
    let content = string.as_single_part_string()?.content_range();
    Some(Fix::unsafe_edit(Edit::range_replacement(
        "n".to_string(),
        content,
    )))
}
