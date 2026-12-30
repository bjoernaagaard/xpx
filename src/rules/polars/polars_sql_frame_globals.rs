use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_python_semantic::BindingKind;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-sql-frame-globals",
    name: "polars-sql-frame-globals",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Prefer explicit Polars SQL frame bindings.",
};

const MESSAGE: &str = "Polars SQL can resolve table names from the surrounding Python scope, including local variables. Use SQLContext with explicit frame bindings to make the inputs clear.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let fix = match call.arguments.find_positional(0) {
        Some(Expr::StringLiteral(query)) if references_table(query.value.to_str()) => {
            bind_single_frame(checker, call, query.value.to_str()).map(Fix::unsafe_edit)
        }
        Some(Expr::FString(query))
            if query
                .value
                .elements()
                .any(|e| e.as_literal().is_some_and(|s| references_table(&s.value)))
                || query.value.literals().any(|s| references_table(&s.value)) =>
        {
            None
        }
        _ => return,
    };
    checker.report_fact(
        &RULE,
        call.range(),
        MESSAGE,
        fix,
        Evidence::note(call.func.range(), "Resolves to polars.sql"),
    );
}

fn references_table(sql: &str) -> bool {
    let words = sql.split_whitespace();
    words.clone().zip(words.skip(1)).any(|(word, table)| {
        word.eq_ignore_ascii_case("from")
            && table.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
    })
}

// Restrict the rewrite to a simple projection of one known frame.
fn bind_single_frame(checker: &Checker<'_>, call: &ExprCall, sql: &str) -> Option<Edit> {
    let attr = call.func.as_attribute_expr()?;
    let mut words = sql.split_whitespace();
    if call.arguments.len() != 1
        || !words.next()?.eq_ignore_ascii_case("select")
        || words.next()? != "*"
        || !words.next()?.eq_ignore_ascii_case("from")
    {
        return None;
    }
    let table = words.next()?;
    if words.next().is_some() || !table.is_ascii() || table.starts_with('_') {
        return None;
    }
    let semantic = checker.semantic();
    let id = semantic.lookup_symbol(table).binding_id()?;
    let binding = semantic.binding(id);
    // Only introduce a bare name for a completed, unconditional frame assignment.
    let stmt = binding.statement(semantic)?;
    let assignment = stmt.as_assign_stmt()?;
    let [Expr::Name(_)] = assignment.targets.as_slice() else {
        return None;
    };
    let value = assignment.value.as_call_expr()?;
    if !semantic.scope_id.is_global()
        || !binding.scope.is_global()
        || !matches!(binding.kind, BindingKind::Assignment)
        || semantic.global_scope().shadowed_binding(id).is_some()
        || checker.slice(binding.range()) != table
        || stmt.end() > call.start()
        || checker
            .module_body()
            .binary_search_by_key(&stmt.start(), Ranged::start)
            .is_err()
        || !super::is_polars(checker, &value.func, "DataFrame")
    {
        return None;
    }
    Some(Edit::range_replacement(
        format!("SQLContext(frames={{{table:?}: {table}}}).execute"),
        attr.attr.range(),
    ))
}
