use ruff_python_ast::{Expr, ExprAttribute, ExprCall};
use ruff_text_size::Ranged;

use super::member;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/target-encoder-fit-then-transform",
    name: "target-encoder-fit-then-transform",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Avoid encoding training rows without cross-fitting.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, method: &ExprAttribute) {
    let Expr::Call(fit) = &*method.value else {
        return;
    };
    let Expr::Attribute(fit_method) = &*fit.func else {
        return;
    };
    let Expr::Call(constructor) = &*fit_method.value else {
        return;
    };
    if fit_method.attr.as_str() != "fit"
        || member(checker, &constructor.func, "preprocessing") != Some("TargetEncoder")
        || has_unpacking(constructor)
        || has_unpacking(fit)
        || has_unpacking(call)
        || fit.arguments.args.len() + fit.arguments.keywords.len() != 2
        || call.arguments.args.len() + call.arguments.keywords.len() != 1
    {
        return;
    }
    let Some(Expr::Name(train)) = fit.arguments.find_argument_value("X", 0) else {
        return;
    };
    let Some(Expr::Name(_)) = fit.arguments.find_argument_value("y", 1) else {
        return;
    };
    let Some(Expr::Name(transformed)) = call.arguments.find_argument_value("X", 0) else {
        return;
    };
    if train.id == transformed.id {
        checker.report(
            &RULE,
            method.attr.range(),
            "This transform uses targets from the same rows. For training features, use TargetEncoder.fit_transform with folds that test each row once.",
        );
    }
}

fn has_unpacking(call: &ExprCall) -> bool {
    call.arguments.args.iter().any(Expr::is_starred_expr) || has_keyword_unpacking(&call.arguments)
}
