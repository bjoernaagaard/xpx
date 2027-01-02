use ruff_python_ast::{Arguments, Expr, ExprContext, ExprSubscript, Number, UnaryOp};
use ruff_text_size::Ranged;

use crate::checker::{Checker, expr_head_name};
use crate::edits::has_class_scope_name_collision;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{ambiguous_class_binding, has_keyword_unpacking};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/exception-only-last-line",
    name: "exception-only-last-line",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Do not take the last line of traceback.format_exception_only.",
};

const MESSAGE: &str = "The last line is a note when the exception has one, so the error message is lost. Join all the lines, or format `type(e).__name__` and `e` yourself.";

pub fn check(checker: &mut Checker<'_>, sub: &ExprSubscript) {
    if sub.ctx != ExprContext::Load || !is_minus_one(&sub.slice) {
        return;
    }
    let Expr::Call(call) = sub.value.as_ref() else {
        return;
    };
    let non_starred_args = call
        .arguments
        .args
        .iter()
        .filter(|arg| !arg.is_starred_expr())
        .count();
    if call.arguments.args.is_empty()
        || non_starred_args > 2
        || may_show_group(&call.arguments)
        || checker.semantic().in_annotation()
        || checker.semantic().in_type_alias_value()
        || !is_format_exception_only(checker, &call.func)
    {
        return;
    }
    checker.report(&RULE, sub.range(), MESSAGE);
}

fn is_minus_one(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::UnaryOp(unary)
            if unary.op == UnaryOp::USub
                && matches!(
                    unary.operand.as_ref(),
                    Expr::NumberLiteral(number)
                        if matches!(&number.value, Number::Int(value) if value.as_u64() == Some(1))
                )
    )
}

fn may_show_group(arguments: &Arguments) -> bool {
    has_keyword_unpacking(arguments)
        || arguments.keywords.iter().any(|kw| {
            kw.arg.as_deref() == Some("show_group")
                && !matches!(&kw.value, Expr::BooleanLiteral(value) if !value.value)
        })
}

fn is_format_exception_only(checker: &Checker<'_>, func: &Expr) -> bool {
    let sem = checker.semantic();
    sem.matches_qualified_name(func, &["traceback", "format_exception_only"])
        && expr_head_name(func)
            .zip(checker.eager_head_binding_scope(func))
            .is_some_and(|(head, scope)| {
                !has_class_scope_name_collision(sem, &head.id)
                    && !ambiguous_class_binding(checker, func)
                    && !checker.is_shadowed_by_active_type_param(&head.id, Some(scope))
                    && checker.resolves_unambiguously_to_module(func, "traceback")
            })
}
