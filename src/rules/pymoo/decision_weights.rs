use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Expr, ExprCall, Number};
use ruff_text_size::Ranged;

use super::pymoo_path;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/decision-weights",
    name: "decision-weights",
    pack: Pack::Pymoo,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass decision weights in the form that the decision method reads.",
};

/// Report `ASF(...).do(F, np.array([...]))` with weights that differ.
pub fn check_asf(checker: &mut Checker<'_>, call: &ExprCall) {
    let Expr::Attribute(method) = &*call.func else {
        return;
    };
    let Expr::Call(decomposition) = &*method.value else {
        return;
    };
    let [_, weights] = &*call.arguments.args else {
        return;
    };
    if method.attr.as_str() != "do"
        || !call.arguments.keywords.is_empty()
        || !is_uneven_weight_array(checker, weights)
        || pymoo_path(checker, &decomposition.func)
            .is_none_or(|path| path.segments() != ["pymoo", "decomposition", "asf", "ASF"])
    {
        return;
    }
    let message = format!(
        "ASF divides each objective by its weight, so the larger weight counts less. With the \
         weights (0.2, 0.8), ASF picked the solution (0.1, 0.9), and with 1 / weights it picked \
         (0.9, 0.1). Pass 1 / {}, as the pymoo guide does, if a larger weight means a more \
         important objective.",
        checker.slice(weights)
    );
    let fix = Fix::unsafe_edit(Edit::insertion("1 / ".to_owned(), weights.start()));
    checker.report_with_fix(&RULE, call.range(), message, fix);
}

fn is_uneven_weight_array(checker: &Checker<'_>, weights: &Expr) -> bool {
    let Expr::Call(array) = weights else {
        return false;
    };
    let ([Expr::List(list)], []) = (&*array.arguments.args, &*array.arguments.keywords) else {
        return false;
    };
    let Some((first, rest)) = list.elts.split_first() else {
        return false;
    };
    let first = ComparableExpr::from(first);
    rest.iter().any(|item| ComparableExpr::from(item) != first)
        && any_over_expr(
            weights,
            |expr| matches!(expr, Expr::NumberLiteral(number) if matches!(number.value, Number::Float(_))),
        )
        && is_numpy_array(checker, array, &["array"])
}

/// Report each weight above 1 that is written out in the argument of `PseudoWeights`.
pub fn check_pseudo_weights(checker: &mut Checker<'_>, call: &ExprCall) {
    let list = match call.arguments.find_positional(0) {
        Some(Expr::List(list)) => list,
        Some(Expr::Call(array)) if is_numpy_array(checker, array, &["array", "asarray"]) => {
            let Some(Expr::List(list)) = array.arguments.find_positional(0) else {
                return;
            };
            list
        }
        _ => return,
    };
    for weight in list.elts.iter().filter(|weight| is_above_one(weight)) {
        let message = format!(
            "PseudoWeights compares the weights with shares that sum to 1, and {} is above 1. The \
             weights (2, 8) picked row 0 of five solutions, where (0.2, 0.8) picked row 3. Divide \
             the weights by their sum.",
            checker.slice(weight)
        );
        checker.report(&RULE, weight.range(), message);
    }
}

fn is_above_one(weight: &Expr) -> bool {
    let Expr::NumberLiteral(number) = weight else {
        return false;
    };
    match &number.value {
        Number::Int(value) => value.as_u64().is_none_or(|value| value > 1),
        Number::Float(value) => *value > 1.0,
        Number::Complex { .. } => false,
    }
}

fn is_numpy_array(checker: &Checker<'_>, call: &ExprCall, functions: &[&str]) -> bool {
    checker
        .semantic()
        .resolve_qualified_name(&call.func)
        .is_some_and(
            |path| matches!(path.segments(), ["numpy", function] if functions.contains(function)),
        )
        && checker.resolves_unambiguously_to_module(&call.func, "numpy")
}
