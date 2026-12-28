use super::same;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall, Operator};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/pinball-linprog",
    name: "pinball-linprog",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Use QuantileRegressor for the quantile regression dual.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(bounds) = call
        .arguments
        .find_keyword("bounds")
        .and_then(|k| k.value.as_tuple_expr())
    else {
        return;
    };
    let [Expr::BinOp(lower), upper] = bounds.elts.as_slice() else {
        return;
    };
    if lower.op == Operator::Sub
        && checker.slice(&*lower.right) == "1"
        && same(&lower.left, upper)
        && checker
            .semantic()
            .matches_qualified_name(&call.func, &["scipy", "optimize", "linprog"])
        && checker.resolves_unambiguously_to_module(&call.func, "scipy")
    {
        let p = checker.slice(upper);
        checker.report(&RULE, call.range(), format!(r#"These bounds solve the dual of quantile regression at {p}. Use QuantileRegressor(quantile={p}, alpha=..., solver="highs") to fit the coefficients."#));
    }
}
