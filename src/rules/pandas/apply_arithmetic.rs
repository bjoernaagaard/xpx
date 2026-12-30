use ruff_python_ast::Expr;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, ValueCallback, can_write_receiver, column_expression, is_arithmetic, receiver_source,
    report_rewrite,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/apply-arithmetic",
    name: "apply-arithmetic",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace arithmetic inside `apply` or `map` with the same arithmetic on the whole column.",
};

pub(super) fn check<'a>(checker: &mut Checker<'a>, site: &ValueCallback<'a>) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(lambda) = site.lambda else {
        return;
    };
    if !matches!(lambda.body, Expr::BinOp(_) | Expr::UnaryOp(_))
        || !is_arithmetic(lambda.body, &|expr| lambda.is_parameter(expr))
        || is_python_container(site.receiver)
    {
        return;
    }
    let (text, uses) = lambda.body_on_column(checker, receiver_source(checker, site.call));
    let text = column_expression(checker, site.call, lambda.body, text);
    let message = format!("Arithmetic per value runs in Python. Write {text} on the whole column.");
    let rewrite = can_write_receiver(site.receiver, uses).then(|| Rewrite::from(text));
    report_rewrite(checker, &RULE, site.call, message, rewrite);
}

fn is_python_container(expr: &Expr) -> bool {
    expr.is_literal_expr()
        || matches!(
            expr,
            Expr::List(_)
                | Expr::Set(_)
                | Expr::Dict(_)
                | Expr::Tuple(_)
                | Expr::ListComp(_)
                | Expr::SetComp(_)
                | Expr::DictComp(_)
        )
}
