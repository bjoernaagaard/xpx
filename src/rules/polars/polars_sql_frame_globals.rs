use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_python_semantic::BindingKind;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-sql-frame-globals",
    name: "polars-sql-frame-globals",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Prefer explicit Polars SQL frame bindings.",
};

const MESSAGE: &str = "Polars sql resolves table names from Python globals. Use SQLContext with explicit table bindings when the query should depend on named inputs.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(query) = call
        .arguments
        .find_positional(0)
        .and_then(|arg| arg.as_string_literal_expr())
    else {
        return;
    };
    let sql = query.value.to_str();
    let mut words = sql.split_whitespace();
    if !words.any(|word| word.eq_ignore_ascii_case("from"))
        || !words
            .next()
            .is_some_and(|table| table.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_'))
    {
        return;
    }
    let fix = bind_single_frame(checker, call, sql).map(Fix::unsafe_edit);
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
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
    if words.next().is_some() || !table.is_ascii() {
        return None;
    }
    let semantic = checker.semantic();
    let binding = semantic.binding(semantic.lookup_symbol(table).binding_id()?);
    if binding.start() >= call.start() || !matches!(binding.kind, BindingKind::Assignment) {
        return None;
    }
    Some(Edit::range_replacement(
        format!("SQLContext(frames={{{table:?}: {table}}}).execute"),
        attr.attr.range(),
    ))
}
