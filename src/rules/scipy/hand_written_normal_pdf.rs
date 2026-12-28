use ruff_python_ast::{Expr, ExprBinOp, Operator, UnaryOp};
use ruff_text_size::Ranged;

use super::{binary, module_member, same};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/hand-written-normal-pdf",
    name: "hand-written-normal-pdf",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use scipy.stats.norm.pdf for the standard normal density.",
};

pub fn check(checker: &mut Checker<'_>, division: &ExprBinOp) {
    let (Expr::Call(exp), Expr::Call(sqrt)) = (&*division.left, &*division.right) else {
        return;
    };
    let ([power], [product]) = (&*exp.arguments.args, &*sqrt.arguments.args) else {
        return;
    };
    let Some((two, pi)) = binary(product, Operator::Mult) else {
        return;
    };
    if !super::two(checker, two)
        || !exp.arguments.keywords.is_empty()
        || !sqrt.arguments.keywords.is_empty()
    {
        return;
    }
    let Some(value) = standardized_value(checker, power) else {
        return;
    };
    let Some(module) = ["numpy", "math"].into_iter().find(|module| {
        module_member(checker, &exp.func, module, "exp")
            && module_member(checker, &sqrt.func, module, "sqrt")
            && module_member(checker, pi, module, "pi")
    }) else {
        return;
    };
    let fix = if module == "numpy" {
        super::replace_with_member(
            checker,
            division,
            "scipy.stats",
            "norm",
            format!("norm.pdf({})", super::call_arg_slice(checker, value)),
        )
    } else {
        None
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        division.range(),
        format!(
            "This writes the standard normal density by hand. Use scipy.stats.norm.pdf({}).",
            checker.slice(value)
        ),
        fix,
    );
}

fn standardized_value<'a>(checker: &Checker<'_>, power: &'a Expr) -> Option<&'a Expr> {
    let (left, right) = binary(power, Operator::Mult)?;
    let (factor, value) = if let Some((factor, value)) = binary(left, Operator::Mult) {
        if !same(value, right) {
            return None;
        }
        (factor, value)
    } else {
        let (value, two) = binary(right, Operator::Pow)?;
        if checker.slice(two) != "2" {
            return None;
        }
        (left, value)
    };
    let Expr::UnaryOp(sign) = factor else {
        return None;
    };
    (sign.op == UnaryOp::USub && checker.slice(&*sign.operand) == "0.5").then_some(value)
}
