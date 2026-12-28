use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/hv-reference-point",
    name: "hv-reference-point",
    pack: Pack::Pymoo,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Give the hypervolume one fixed reference point that is worse than every solution.",
};

const AT_THE_LARGEST_VALUES: &str = "A reference point at the largest value of each objective gives no volume to the solutions \
     that hold those values. Two extreme solutions alone scored 0.0, and three solutions scored \
     0.09 where the fixed point (1, 1) gave 0.37. Use one fixed point that is worse than every \
     solution in every objective, and keep it for every run you compare.";

/// Check a call that builds `HV` or `Hypervolume`.
pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if call.arguments.is_empty() {
        let message = format!(
            "{} needs a reference point, and without one it raises AssertionError, \"For \
             Hypervolume a reference point needs to be provided!\". Pass ref_point, a point that \
             is worse than every solution in every objective.",
            checker.slice(&*call.func)
        );
        checker.report_full(&RULE, Severity::Error, call.range(), message, None);
        return;
    }
    if let Some(keyword) = call.arguments.find_keyword("ref_point")
        && is_largest_value_per_objective(&keyword.value)
    {
        let fix = Fix::unsafe_edit(Edit::insertion(" * 1.1".to_owned(), keyword.value.end()));
        checker.report_with_fix(&RULE, keyword.range(), AT_THE_LARGEST_VALUES, fix);
    }
}

/// Match `F.max(axis=0)`, `F.max(0)`, `np.max(F, axis=0)` and `np.amax(F, axis=0)`.
fn is_largest_value_per_objective(value: &Expr) -> bool {
    let Expr::Call(call) = value else {
        return false;
    };
    let Expr::Attribute(function) = &*call.func else {
        return false;
    };
    let has_axis = match &*call.arguments.keywords {
        [] => false,
        [axis] if axis.arg.as_deref() == Some("axis") && is_zero(&axis.value) => true,
        _ => return false,
    };
    match (function.attr.as_str(), &*call.arguments.args) {
        ("max", []) | ("max" | "amax", [_]) if has_axis => true,
        ("max", [axis]) => is_zero(axis),
        _ => false,
    }
}

fn is_zero(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::NumberLiteral(number) if matches!(&number.value, Number::Int(value) if *value == 0)
    )
}
