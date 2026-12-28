use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::any_over_body;
use ruff_python_ast::{Expr, Stmt, StmtFunctionDef, StmtReturn};
use ruff_text_size::{Ranged, TextRange};

use super::{enclosing_class, inherits_problem};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/evaluate-returns-value",
    name: "evaluate-returns-value",
    pack: Pack::Pymoo,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Write the objectives to out, because pymoo ignores what _evaluate returns.",
};

const MESSAGE: &str = "pymoo ignores what _evaluate returns and reads the objectives from out, \
                       which this method never writes. Every objective then comes back as inf, and \
                       GA returned res.F = [inf] without an error. Write the value to out[\"F\"].";

pub fn check(checker: &mut Checker<'_>, statement: &StmtReturn) {
    let Some(value) = &statement.value else {
        return;
    };
    if value.is_none_literal_expr()
        || matches!(&**value, Expr::Name(name) if name.id == "NotImplemented")
    {
        return;
    }
    let function = checker
        .semantic()
        .current_statements()
        .find_map(Stmt::as_function_def_stmt);
    if !function.is_some_and(ignores_out)
        || !enclosing_class(checker).is_some_and(|class| inherits_problem(checker, class))
    {
        return;
    }
    let value_start = checker
        .tokens()
        .in_range(statement.range())
        .get(1)
        .map_or(value.start(), Ranged::start);
    let fix = Fix::unsafe_edit(Edit::range_replacement(
        "out[\"F\"] = ".to_owned(),
        TextRange::new(statement.start(), value_start),
    ));
    checker.report_with_fix(&RULE, statement.range(), MESSAGE, fix);
}

/// Returns `true` for an `_evaluate(self, x, out, ...)` that never names `out` in its body.
fn ignores_out(function: &StmtFunctionDef) -> bool {
    let parameters = &function.parameters;
    function.name.as_str() == "_evaluate"
        && parameters
            .posonlyargs
            .iter()
            .chain(&parameters.args)
            .nth(2)
            .is_some_and(|parameter| parameter.parameter.name.as_str() == "out")
        && !any_over_body(
            &function.body,
            |expr| matches!(expr, Expr::Name(name) if name.id == "out"),
        )
}
