use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::coreforecast::is_nonpositive_int_literal;
use crate::rules::linearmodels::has_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "coreforecast/boxcox-guerrero-without-season-length",
    name: "boxcox-guerrero-without-season-length",
    pack: Pack::Coreforecast,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "LocalBoxCoxScaler with method=\"guerrero\" requires a positive season_length.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if !checker.is_rule_enabled(&RULE) || has_unpacking(&call.arguments) {
        return;
    }

    let Some(Expr::StringLiteral(method)) = call.arguments.find_argument_value("method", 0) else {
        return;
    };
    if method.value.to_str() != "guerrero" {
        return;
    }

    let missing_or_nonpositive = match call.arguments.find_argument_value("season_length", 1) {
        None => true,
        Some(Expr::NoneLiteral(_)) => true,
        Some(expr) => is_nonpositive_int_literal(expr),
    };
    if !missing_or_nonpositive {
        return;
    }

    let message = "LocalBoxCoxScaler with method=\"guerrero\" requires a positive season_length and raises ValueError without it. Pass season_length=<period> or use method=\"loglik\" on strictly positive data.";
    checker.report_fact(
        &RULE,
        call.range(),
        message,
        None,
        Evidence::note(method.range(), "Box-Cox method is Guerrero"),
    );
}
