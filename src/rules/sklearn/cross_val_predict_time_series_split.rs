use super::member;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{has_keyword_unpacking, in_raises_context};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/cross-val-predict-time-series-split",
    name: "cross-val-predict-time-series-split",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Avoid TimeSeriesSplit with cross_val_predict.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(cv) = call.arguments.find_keyword("cv") else {
        return;
    };
    if member(checker, &call.func, "model_selection") != Some("cross_val_predict")
        || has_unpacking(call)
    {
        return;
    }
    let Expr::Call(value) = &cv.value else {
        return;
    };
    if has_unpacking(value) {
        return;
    }
    let constructor = if let Expr::Attribute(attribute) = &*value.func {
        if attribute.attr.as_str() == "split" {
            let Expr::Call(constructor) = &*attribute.value else {
                return;
            };
            constructor
        } else {
            value
        }
    } else {
        value
    };
    if has_unpacking(constructor)
        || member(checker, &constructor.func, "model_selection") != Some("TimeSeriesSplit")
        || in_raises_context(checker)
    {
        return;
    }
    checker.report(
        &RULE,
        cv.range(),
        "TimeSeriesSplit leaves initial rows untested. cross_val_predict requires each row to be tested exactly once. Use cross_validate for fold scores.",
    );
}

fn has_unpacking(call: &ExprCall) -> bool {
    call.arguments.args.iter().any(Expr::is_starred_expr) || has_keyword_unpacking(&call.arguments)
}
