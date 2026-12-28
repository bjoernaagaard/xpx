use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Stmt, StmtFunctionDef, whitespace::indentation};
use ruff_source_file::LineRanges;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/deprecated-without-decorator",
    name: "deprecated-without-decorator",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Mark deprecated functions with a decorator.",
};

const MESSAGE: &str = "This function warns that it is deprecated only when it runs. Mark it with @deprecated from warnings or typing_extensions, so the type checker reports every call to it.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let sem = checker.semantic();
    let Stmt::Expr(stmt) = sem.current_statement() else {
        return;
    };
    let Some(Stmt::FunctionDef(func)) = sem.current_statement_parent() else {
        return;
    };
    if stmt.value.range() != call.range()
        || !sem.matches_qualified_name(&call.func, &["warnings", "warn"])
    {
        return;
    }
    let Some(category) = call.arguments.iter_source_order().find_map(|arg| {
        let name = match arg.value() {
            Expr::Name(n) => n.id.as_str(),
            Expr::Attribute(a) => a.attr.as_str(),
            _ => return None,
        };
        matches!(name, "DeprecationWarning" | "PendingDeprecationWarning").then_some(arg.value())
    }) else {
        return;
    };
    // A star import can make the explicitly spelled warning ambiguous at runtime.
    // Keep the syntactic diagnostic but only move a proven import to the decorator.
    let unambiguous = checker.resolves_unambiguously_to_module(&call.func, "warnings");
    if !unambiguous && !matches!(checker.slice(call.func.as_ref()), "warn" | "warnings.warn") {
        return;
    }
    let fix = if unambiguous {
        decorate(checker, func, call, category)
    } else {
        None
    };
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}

fn decorate(
    checker: &Checker<'_>,
    func: &StmtFunctionDef,
    call: &ExprCall,
    category: &Expr,
) -> Option<Fix> {
    let source = checker.source();
    let stmt = checker.semantic().current_statement();
    let indent = indentation(source, func)?;
    indentation(source, stmt)?;
    if ruff_python_trivia::has_trailing_content(stmt.end(), source)
        || !func.decorator_list.is_empty()
        || checker.indexer().comment_ranges().intersects(stmt.range())
    {
        return None;
    }
    let message = call
        .arguments
        .find_argument_value("message", 0)?
        .as_string_literal_expr()?;
    let attr = call.func.as_attribute_expr()?;
    let module = attr.value.as_name_expr()?.id.as_str();
    if checker.semantic().current_scope().has(module) {
        return None;
    }
    let category = if checker
        .semantic()
        .match_builtin_expr(category, "DeprecationWarning")
    {
        ""
    } else if checker
        .semantic()
        .match_builtin_expr(category, "PendingDeprecationWarning")
    {
        ", category=PendingDeprecationWarning"
    } else {
        return None;
    };
    let nl = checker.stylist().line_ending().as_str();
    let dec = format!(
        "@{module}.deprecated({}{category}){nl}{indent}",
        checker.slice(message)
    );
    let remove = if func.body.len() == 1 {
        Edit::range_replacement("pass".to_owned(), stmt.range())
    } else {
        let lines = source.full_lines_range(stmt.range());
        if checker.indexer().comment_ranges().intersects(lines) {
            Edit::range_deletion(stmt.range())
        } else {
            Edit::range_deletion(lines)
        }
    };
    Some(Fix::unsafe_edits(
        Edit::insertion(dec, func.start()),
        [remove],
    ))
}
