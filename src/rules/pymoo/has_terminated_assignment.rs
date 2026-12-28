use ruff_python_ast::helpers::{any_over_expr, is_const_false};
use ruff_python_ast::{Expr, ExprName, StmtAssign};
use ruff_text_size::Ranged;

use super::assigned_values;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/has-terminated-assignment",
    name: "has-terminated-assignment",
    pack: Pack::Pymoo,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Give a loaded algorithm a new termination instead of setting has_terminated.",
};

pub fn check(checker: &mut Checker<'_>, assign: &StmtAssign) {
    if !is_const_false(&assign.value) {
        return;
    }
    let Some(algorithm) = assign.targets.iter().find_map(finished_object) else {
        return;
    };
    let name = algorithm.id.as_str();
    if !assigned_values(checker, name)
        .any(|value| any_over_expr(value, |expr| is_load_call(checker, expr)))
    {
        return;
    }
    let message = format!(
        "has_terminated is not read since pymoo 0.6.0, so a loaded algorithm that had finished \
         stays finished. It ran 0 more generations after this line, and 15 more after it got a new \
         termination. Write {name}.termination = MaximumGenerationTermination(n), with the class \
         from pymoo.termination.max_gen and n the total number of generations."
    );
    checker.report(&RULE, assign.range(), message);
}

fn finished_object(target: &Expr) -> Option<&ExprName> {
    let attribute = target.as_attribute_expr()?;
    attribute
        .value
        .as_name_expr()
        .filter(|_| attribute.attr.as_str() == "has_terminated")
        .filter(|name| !matches!(name.id.as_str(), "self" | "cls"))
}

fn is_load_call(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    // The spec takes a bare `load` from any module, such as joblib.
    matches!(&*call.func, Expr::Name(name) if name.id == "load")
        || checker
            .semantic()
            .resolve_qualified_name(&call.func)
            .is_some_and(|path| {
                matches!(path.segments(), [root @ ("numpy" | "pickle" | "dill"), "load"]
                    if checker.resolves_unambiguously_to_module(&call.func, root))
            })
}
