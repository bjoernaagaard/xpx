use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, StmtAssign};
use ruff_text_size::Ranged;

use super::{ProblemBase, can_be_elementwise, enclosing_class, inherits};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/objectives-stacked-by-row",
    name: "objectives-stacked-by-row",
    pack: Pack::Pymoo,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Stack the objectives of a population as columns, not as rows.",
};

/// Check an assignment such as `out["F"] = np.array([f1, f2])`.
pub fn check(checker: &mut Checker<'_>, assign: &StmtAssign) {
    let Expr::Call(call) = &*assign.value else {
        return;
    };
    let ([Expr::List(list)], [], Expr::Attribute(function)) = (
        &*call.arguments.args,
        &*call.arguments.keywords,
        &*call.func,
    ) else {
        return;
    };
    if list.elts.len() < 2
        || !assign.targets.iter().any(is_problem_output)
        || !stacks_rows(checker, &call.func)
        || !enclosing_class(checker).is_some_and(|class| {
            inherits(checker, class, ProblemBase::Problem) && !can_be_elementwise(class)
        })
    {
        return;
    }
    let module = checker.slice(&*function.value);
    let message = format!(
        "{} of a list has one row per objective, and pymoo reshapes it to one row per solution \
         without transposing, so each solution gets the wrong values. Two objectives over four \
         solutions came back as [[0.1, 0.3], [0.5, 0.7], [10.2, 10.4], [10.6, 10.8]], and NSGA2 \
         then reported a least f2 of 0.003 where the true least is 10. Write \
         {module}.column_stack({}).",
        checker.slice(function),
        checker.slice(list)
    );
    let fix = Fix::unsafe_edit(Edit::range_replacement(
        "column_stack".to_owned(),
        function.attr.range(),
    ));
    checker.report_with_fix(&RULE, call.range(), message, fix);
}

/// Match `out["F"]`, `out["G"]` and `out["H"]`.
fn is_problem_output(target: &Expr) -> bool {
    matches!(
        target,
        Expr::Subscript(subscript)
            if subscript.value.is_name_expr()
                && matches!(
                    &*subscript.slice,
                    Expr::StringLiteral(key) if matches!(key.value.to_str(), "F" | "G" | "H")
                )
    )
}

/// Match a function of `numpy`, or of a differentiable copy of it, that makes each item a row.
fn stacks_rows(checker: &Checker<'_>, function: &Expr) -> bool {
    let Some(path) = checker.semantic().resolve_qualified_name(function) else {
        return false;
    };
    let [
        module @ ..,
        "array" | "asarray" | "vstack" | "stack" | "row_stack",
    ] = path.segments()
    else {
        return false;
    };
    matches!(
        module,
        ["numpy"] | ["autograd", "numpy"] | ["pymoo", "gradient", "toolbox"]
    ) && checker.resolves_unambiguously_to_module(function, module[0])
}
