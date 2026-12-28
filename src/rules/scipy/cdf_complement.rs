use ruff_python_ast::{Expr, ExprBinOp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/cdf-complement",
    name: "cdf-complement",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Call the opposite tail method instead of subtracting cdf or sf from one.",
};

pub fn check(checker: &mut Checker<'_>, bin: &ExprBinOp) {
    let Expr::Call(call) = &*bin.right else {
        return;
    };
    let Expr::Attribute(attr) = &*call.func else {
        return;
    };
    let (method, opposite, tail) = match attr.attr.as_str() {
        "cdf" => ("cdf", "sf", "right"),
        "sf" => ("sf", "cdf", "left"),
        _ => return,
    };
    if !matches!(checker.slice(&*bin.left), "1" | "1.0" | "1.")
        || super::has_comment(checker, bin)
        || !super::distribution_matches(checker, &attr.value, |dist| measured(method, dist))
    {
        return;
    }
    let mut replacement = checker.slice(call).to_owned();
    let name = attr.attr.range() - call.start();
    replacement.replace_range(name.to_std_range(), opposite);
    let dist = checker.slice(&*attr.value);
    let message = format!(
        "Subtracting {dist}.{method} from 1 drops the digits of a small {tail} tail and gives 0 \
         once the {method} rounds to 1. In the runs that lost up to all 16 digits, and \
         {dist}.{opposite} was never a digit worse. Write {replacement}."
    );
    let range = super::operand_range(checker, bin);
    checker.report_with_fix(
        &RULE,
        bin.range(),
        message,
        super::replace_expression(checker, range, replacement),
    );
}

fn measured(method: &str, dist: &str) -> bool {
    match dist {
        "norm" | "t" | "chi2" | "gamma" | "expon" | "logistic" | "cauchy" | "laplace" => true,
        "beta" | "pareto" => method == "cdf",
        "lognorm" | "f" | "poisson" => method == "sf",
        _ => false,
    }
}
