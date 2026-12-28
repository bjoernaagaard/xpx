use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprBinOp, comparable::ComparableExpr};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/fraction-to-float",
    name: "fraction-to-float",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Convert a fraction directly with float().",
};

const MESSAGE: &str = "float($F) converts a Fraction with one correctly rounded division. Write float($F) instead of dividing its numerator by its denominator.";

pub fn check(checker: &mut Checker<'_>, division: &ExprBinOp) {
    let Some((left, right)) = operands(checker, division) else {
        return;
    };
    if left.attr.as_str() != "numerator"
        || right.attr.as_str() != "denominator"
        || ComparableExpr::from(left.value.as_ref()) != ComparableExpr::from(right.value.as_ref())
    {
        return;
    }
    let fraction = left.value.as_ref();
    let message = MESSAGE.replace("$F", checker.slice(fraction));
    let fix = (checker.semantic().has_builtin_binding("float")
        && !checker
            .indexer()
            .comment_ranges()
            .intersects(division.range())
        && !matches!(fraction, Expr::Yield(_) | Expr::YieldFrom(_)))
    .then(|| {
        let value = super::render(checker, fraction);
        Fix::unsafe_edit(Edit::range_replacement(
            format!("float({value})"),
            division.range(),
        ))
    });
    checker.report_full(&RULE, RULE.severity, division.range(), message, fix);
}

fn operands<'a>(
    checker: &Checker<'_>,
    division: &'a ExprBinOp,
) -> Option<(
    &'a ruff_python_ast::ExprAttribute,
    &'a ruff_python_ast::ExprAttribute,
)> {
    match (division.left.as_ref(), division.right.as_ref()) {
        (Expr::Attribute(a), Expr::Attribute(b)) => Some((a, b)),
        (Expr::Call(a), Expr::Call(b)) => {
            let [left, right] = [a, b].map(|call| {
                let [Expr::Attribute(attr)] = call.arguments.args.as_ref() else {
                    return None;
                };
                (call.arguments.keywords.is_empty()
                    && checker.semantic().match_builtin_expr(&call.func, "int"))
                .then_some(attr)
            });
            Some((left?, right?))
        }
        _ => None,
    }
}
