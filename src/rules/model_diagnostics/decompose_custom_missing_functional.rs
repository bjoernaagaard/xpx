use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::set_keyword_value;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "model_diagnostics/decompose-custom-missing-functional",
    name: "decompose-custom-missing-functional",
    pack: Pack::ModelDiagnostics,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Require explicit `functional=` in `decompose()` for custom callables without `.functional`.",
};

const MESSAGE: &str = "decompose() raises ValueError when scoring_function is a custom callable without a .functional attribute and functional= is omitted or None. Pass functional=\"mean\", \"median\", \"quantile\", or \"expectile\" (or use a model_diagnostics.scoring class).";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) || has_keyword_unpacking(&call.arguments) {
        return;
    }

    let Some(scoring_kw) = call.arguments.find_keyword("scoring_function") else {
        return;
    };

    if call
        .arguments
        .find_keyword("functional")
        .is_some_and(|kw| !kw.value.is_none_literal_expr())
    {
        return;
    }

    let known_functional = match &scoring_kw.value {
        Expr::Lambda(_) => Some(None),
        expr => known_metric_functional(checker, expr).map(Some),
    };
    let Some(known_functional) = known_functional else {
        return;
    };

    if let Some(functional) = known_functional
        && let Some(edit) = set_keyword_value(checker, &call.arguments, "functional", functional)
    {
        checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edit(edit));
    } else {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}

fn known_metric_functional(checker: &Checker<'_>, expr: &Expr) -> Option<&'static str> {
    if let Some(qname) = checker.semantic().resolve_qualified_name(expr) {
        if !checker.resolves_unambiguously_to_module(expr, "sklearn") {
            return None;
        }
        return qname
            .segments()
            .last()
            .and_then(|last| metric_functional(last));
    }
    let name = match expr {
        Expr::Name(name) => {
            if checker.semantic().resolve_name(name).is_some() {
                return None;
            }
            name.id.as_str()
        }
        Expr::Attribute(attr) => attr.attr.as_str(),
        _ => return None,
    };
    metric_functional(name)
}

fn metric_functional(name: &str) -> Option<&'static str> {
    match name {
        "mean_squared_error"
        | "root_mean_squared_error"
        | "log_loss"
        | "brier_score_loss"
        | "mean_poisson_deviance"
        | "mean_gamma_deviance"
        | "mean_tweedie_deviance" => Some("\"mean\""),
        "mean_absolute_error" => Some("\"median\""),
        "mean_pinball_loss" => Some("\"quantile\""),
        _ => None,
    }
}
