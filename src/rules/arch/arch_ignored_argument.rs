use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Keyword};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::{
    Callee, expected_to_raise, has_keyword_unpacking, int_value, is_option, is_other_power,
    keyword_value,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "arch/arch-ignored-argument",
    name: "arch-ignored-argument",
    pack: Pack::Arch,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Drop arguments that `arch` accepts and never reads for this model or test.",
};

const LAGS_MESSAGE: &str = "arch_model ignores lags when mean is \"constant\", \"zero\" or \"ls\", and \"constant\" is the default, so this model has no lagged terms. A fit with lags=2 gave the same parameters as one without it on arch 9.0.0. Pass mean=\"AR\" to get the lags, or drop lags.";
const REGRESSORS_MESSAGE: &str = "arch_model ignores x when mean is \"constant\", \"zero\", \"ar\" or \"har\", and \"constant\" is the default, so the regressors are not in this model. A fit with x gave the same parameters as one without it on arch 9.0.0. Pass mean=\"ARX\", \"HARX\" or \"LS\" to use them, or drop x.";
const POWER_MESSAGE: &str = "arch_model ignores power when vol is \"egarch\", \"aparch\", \"fiaparch\" or \"ngarch\". A fit with power=1.0 gave the same parameters as one with power=2.0 on arch 9.0.0. Drop power, or pass vol=\"garch\" for a model in that power.";
const FIGARCH_MESSAGE: &str = "arch_model ignores o when vol is \"figarch\", which has no asymmetric term. A fit with o=1 gave the same parameters as one with o=0 on arch 9.0.0. Pass vol=\"fiaparch\" for an asymmetric model with long memory, or drop o.";
const SIMULATION_MESSAGE: &str = "forecast reads random_state only when method is \"bootstrap\", so this simulation is not seeded. Two calls with RandomState(0) gave 2.586 and 2.598 for the same step on arch 9.0.0. Give the model a seeded distribution, such as Normal(seed=0), or pass a seeded rng.";
const BOOTSTRAP_MESSAGE: &str = "forecast reads rng only when method is \"simulation\", so this bootstrap is not seeded. Two calls with the same seeded rng gave 2.588 and 2.470 for the same step on arch 9.0.0. Pass random_state=np.random.RandomState(0), which gave the same forecast twice.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, callee: Callee<'a>) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    match callee {
        Callee::Arch("arch_model") => {
            check_mean_arguments(checker, call);
            check_volatility_arguments(checker, call);
        }
        Callee::Arch("ADF" | "DFGLS" | "ZivotAndrews") => check_lag_search(checker, call),
        Callee::Method {
            name: "forecast", ..
        } => check_forecast_seed(checker, call),
        _ => {}
    }
}

/// `lags` and `x`, which only some mean models read.
fn check_mean_arguments(checker: &mut Checker<'_>, call: &ExprCall) {
    let arguments = &call.arguments;
    // `mean` is the third parameter of `arch_model`.
    if arguments.args.len() > 2
        || arguments.args.iter().any(Expr::is_starred_expr)
        || has_keyword_unpacking(arguments)
    {
        return;
    }
    let mean = keyword_value(call, "mean");
    if mean.is_none_or(|mean| is_option(mean, &["constant", "zero", "ls"]))
        && let Some(lags) = arguments.find_keyword("lags")
        && has_lags(&lags.value)
    {
        report_keyword(checker, call, lags, LAGS_MESSAGE);
    }
    if mean.is_none_or(|mean| is_option(mean, &["constant", "zero", "ar", "har"])) {
        if let Some(regressors) = arguments.find_keyword("x")
            && !regressors.value.is_none_literal_expr()
        {
            report_keyword(checker, call, regressors, REGRESSORS_MESSAGE);
        } else if let Some(
            regressors @ (Expr::Name(_) | Expr::Attribute(_) | Expr::Subscript(_) | Expr::Call(_)),
        ) = arguments.args.get(1)
        {
            let edit = Edit::range_replacement("None".to_string(), regressors.range());
            checker.report_with_fix(
                &RULE,
                regressors.range(),
                REGRESSORS_MESSAGE,
                Fix::unsafe_edit(edit),
            );
        }
    }
}

fn has_lags(lags: &Expr) -> bool {
    match lags {
        Expr::List(list) => list.elts.iter().any(|lag| int_value(lag).is_some()),
        _ => is_positive_int(lags),
    }
}

fn is_positive_int(value: &Expr) -> bool {
    int_value(value).is_some_and(|value| value > 0)
}

/// `o`, `q` and `power`, which only some volatility processes read.
fn check_volatility_arguments(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(vol) = keyword_value(call, "vol") else {
        return;
    };
    let is_arch = is_option(vol, &["arch", "harch"]);
    let is_figarch = is_option(vol, &["figarch"]);
    let ignores_power = is_option(vol, &["egarch", "aparch", "fiaparch", "ngarch"]);
    if !is_arch && !is_figarch && !ignores_power {
        return;
    }
    for keyword in &call.arguments.keywords {
        let Some(name @ ("o" | "q" | "power")) = keyword.arg.as_deref() else {
            continue;
        };
        let changes_model = if name == "power" {
            is_other_power(&keyword.value)
        } else {
            is_positive_int(&keyword.value)
        };
        if !changes_model {
            continue;
        }
        if is_arch {
            let message = format!(
                "arch_model ignores {name} when vol is \"arch\" or \"harch\", which read p only, so this is not the model that {name} describes. A fit with another {name} gave the same parameters on arch 9.0.0. Pass vol=\"garch\" to use {name}, or drop it."
            );
            report_keyword(checker, call, keyword, message);
        } else if ignores_power && name == "power" {
            report_keyword(checker, call, keyword, POWER_MESSAGE);
        } else if is_figarch && name == "o" {
            report_keyword(checker, call, keyword, FIGARCH_MESSAGE);
        }
    }
}

/// `method` and `max_lags`, which steer a search that a number for `lags` turns off.
fn check_lag_search(checker: &mut Checker<'_>, call: &ExprCall) {
    let lags = keyword_value(call, "lags").or_else(|| call.arguments.args.get(1));
    if lags.and_then(int_value).is_none() {
        return;
    }
    for name in ["method", "max_lags"] {
        let Some(keyword) = call.arguments.find_keyword(name) else {
            continue;
        };
        if keyword.value.is_none_literal_expr()
            || (name == "max_lags" && expected_to_raise(checker))
        {
            continue;
        }
        let message = format!(
            "{} searches for a lag length only when lags is not given, so {name} is ignored here. With lags=4 the statistic was the same for method \"aic\", \"bic\" and \"t-stat\" and for max_lags 2 and 20 on arch 9.0.0. Drop {name}, or drop lags to let the search choose.",
            checker.slice(&*call.func),
        );
        report_keyword(checker, call, keyword, message);
    }
}

/// The seed that belongs to the other forecast method, on a receiver of any type.
fn check_forecast_seed(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(method) = keyword_value(call, "method") else {
        return;
    };
    let (ignored, read, message) = if is_option(method, &["simulation"]) {
        ("random_state", "rng", SIMULATION_MESSAGE)
    } else if is_option(method, &["bootstrap"]) {
        ("rng", "random_state", BOOTSTRAP_MESSAGE)
    } else {
        return;
    };
    // A volatility process takes four positional arguments in its own `forecast`.
    if call.arguments.args.len() > 3
        || has_keyword_unpacking(&call.arguments)
        || call.arguments.find_keyword(read).is_some()
    {
        return;
    }
    if let Some(keyword) = call.arguments.find_keyword(ignored)
        && !keyword.value.is_none_literal_expr()
    {
        report_keyword(checker, call, keyword, message);
    }
}

fn report_keyword(
    checker: &mut Checker<'_>,
    call: &ExprCall,
    keyword: &Keyword,
    message: impl Into<String>,
) {
    let edit =
        remove_keyword_argument(&call.arguments, keyword, checker.tokens(), checker.source());
    checker.report_full(
        &RULE,
        RULE.severity,
        keyword.range(),
        message,
        edit.map(Fix::unsafe_edit),
    );
}
