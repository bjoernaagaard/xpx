use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number};
use ruff_text_size::Ranged;

use super::handles_errors;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "category_encoders/zero-regularization",
    name: "zero-regularization",
    pack: Pack::CategoryEncoders,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use positive regularization for WOEEncoder and positive smoothing for CountTargetEncoder.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let (param, message) = match name {
        "WOEEncoder" => (
            "regularization",
            "WOEEncoder(regularization=0) codes a category that holds one class alone as inf, with no error. A category of five rows of class 1 came out as inf, against 1.204 with the default 1.0. Pass a regularization above 0.",
        ),
        "CountTargetEncoder" => (
            "smoothing",
            "CountTargetEncoder(smoothing=0) raises ValueError at fit on category_encoders 2.11.2, because the smoothing must be above 0. Pass a small positive number.",
        ),
        _ => return,
    };
    if handles_errors(checker) {
        return;
    }
    let Some(kw) = call.arguments.find_keyword(param) else {
        return;
    };
    if !is_zero_literal(&kw.value) {
        return;
    }
    let fix = (!checker.indexer().comment_ranges().intersects(kw.range()))
        .then(|| Fix::unsafe_edit(Edit::range_replacement("1.0".to_owned(), kw.value.range())));
    checker.report_full(
        RULE.bounded((name == "CountTargetEncoder").then_some("2.11"), None),
        RULE.severity,
        call.range(),
        message,
        fix,
    );
}

fn is_zero_literal(expr: &Expr) -> bool {
    let Expr::NumberLiteral(num) = expr else {
        return false;
    };
    match &num.value {
        Number::Int(int) => *int == 0,
        Number::Float(float) => *float == 0.0,
        Number::Complex { .. } => false,
    }
}
