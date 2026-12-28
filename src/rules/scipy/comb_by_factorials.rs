use ruff_python_ast::{Expr, ExprBinOp, ExprCall, Operator};
use ruff_text_size::Ranged;

use super::{argument_text, binary, same};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/comb-by-factorials",
    name: "comb-by-factorials",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use scipy.special.comb instead of a ratio of factorials.",
};

pub fn check(checker: &mut Checker<'_>, bin: &ExprBinOp) {
    let Some([top, first, second]) = factors(bin) else {
        return;
    };
    let (Some(n), Some(a), Some(b)) = (argument(top), argument(first), argument(second)) else {
        return;
    };
    let is_rest = |rest: &Expr, k: &Expr| {
        binary(rest, Operator::Sub).is_some_and(|(left, right)| same(left, n) && same(right, k))
    };
    let (chosen, k) = if is_rest(b, a) {
        (first, a)
    } else if is_rest(a, b) {
        (second, b)
    } else {
        return;
    };
    if !same(&top.func, &first.func)
        || !same(&top.func, &second.func)
        || !checker
            .semantic()
            .matches_qualified_name(&top.func, &["scipy", "special", "factorial"])
        || !checker.resolves_unambiguously_to_module(&top.func, "scipy")
    {
        return;
    }
    // The spec leaves a qualified ratio with a comment alone and reports a bare one.
    let commented = super::has_comment(checker, bin);
    if commented && top.func.is_attribute_expr() {
        return;
    }
    let n = argument_text(checker, top, n);
    let args = format!("({n}, {})", argument_text(checker, chosen, k));
    // Only a file that already imports comb by name gets a fix for the bare form.
    let comb = super::existing_replacement(checker, top, "scipy.special", "comb");
    let advice = match &comb {
        Some(comb) => format!("Write {comb}{args}."),
        None => format!("Import scipy.special.comb and write comb{args}."),
    };
    let fix = comb.filter(|_| !commented).map(|comb| {
        let range = super::operand_range(checker, bin);
        super::replace_expression(checker, range, format!("{comb}{args}"))
    });
    let factorial = checker.slice(&*top.func);
    checker.report_full(
        &RULE,
        RULE.severity,
        bin.range(),
        format!(
            "{factorial} overflows to inf above 170, so this ratio is inf or nan once {n} passes \
             170. At 200 and 3 that lost all 16 digits where comb lost none. {advice}"
        ),
        fix,
    );
}

/// Split `a / (b * c)` or `a / b / c` into its three calls.
fn factors(bin: &ExprBinOp) -> Option<[&ExprCall; 3]> {
    let parts = if let Some((first, second)) = binary(&bin.right, Operator::Mult) {
        [&*bin.left, first, second]
    } else {
        let (top, first) = binary(&bin.left, Operator::Div)?;
        [top, first, &*bin.right]
    };
    let [Expr::Call(top), Expr::Call(first), Expr::Call(second)] = parts else {
        return None;
    };
    Some([top, first, second])
}

// A bare generator argument has no parentheses of its own, so it cannot move to another call.
fn argument(call: &ExprCall) -> Option<&Expr> {
    match &*call.arguments.args {
        [arg] if call.arguments.keywords.is_empty() && !arg.is_generator_expr() => Some(arg),
        _ => None,
    }
}
