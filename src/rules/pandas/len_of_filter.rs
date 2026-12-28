use ruff_python_ast::{Expr, ExprCall, Operator, UnaryOp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{is_test_path, replacement, single_index};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/len-of-filter",
    name: "len-of-filter",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Sum a mask to count its rows instead of building the filtered frame.",
};

/// Check `len(df[df["a"] > 50])`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let ([rows], []) = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return;
    };
    let Some((frame, mask)) = single_index(rows) else {
        return;
    };
    if !is_dotted_name(frame)
        || !combines_values(mask)
        || !checker.semantic().match_builtin_expr(&call.func, "len")
        || is_test_path(checker.path())
    {
        return;
    }
    let text = format!("int(({}).sum())", checker.slice(mask));
    let message =
        format!("Sum the mask instead of building the filtered frame to count it. Write {text}.");
    let fix = checker
        .semantic()
        .has_builtin_binding("int")
        .then(|| replacement(checker, call.range(), text))
        .flatten();
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

/// Returns `true` for `df`, `self.df` and `df.loc`.
fn is_dotted_name(expr: &Expr) -> bool {
    match expr {
        Expr::Name(_) => true,
        Expr::Attribute(attr) => is_dotted_name(&attr.value),
        _ => false,
    }
}

/// Returns `true` for a comparison, `&`, `|` and `~`.
fn combines_values(mask: &Expr) -> bool {
    match mask {
        Expr::Compare(_) => true,
        Expr::BinOp(binary) => matches!(binary.op, Operator::BitAnd | Operator::BitOr),
        Expr::UnaryOp(unary) => unary.op == UnaryOp::Invert,
        _ => false,
    }
}
