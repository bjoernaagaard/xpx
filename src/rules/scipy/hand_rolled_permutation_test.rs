use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/hand-rolled-permutation-test",
    name: "hand-rolled-permutation-test",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Use scipy.stats.permutation_test for resampling permutations.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let [Expr::Call(tile)] = &*call.arguments.args else {
        return;
    };
    let [values, Expr::Tuple(shape)] = &*tile.arguments.args else {
        return;
    };
    let [_, one] = &*shape.elts else {
        return;
    };
    if call.arguments.keywords.len() == 1
        && call
            .arguments
            .find_keyword("axis")
            .is_some_and(|kw| checker.slice(&kw.value) == "1")
        && checker.slice(one) == "1"
        && tile.arguments.keywords.is_empty()
        && super::module_member(checker, &tile.func, "numpy", "tile")
    {
        checker.report(
            &RULE,
            call.range(),
            format!(
                "This draws permutations of {} by hand. scipy.stats.permutation_test runs \
                 the resampling and computes the (1 + count) / (1 + n) p-value.",
                checker.slice(values)
            ),
        );
    }
}
