use ruff_diagnostics::{Edit, Fix, IsolationLevel};
use ruff_python_ast::{Expr, ExprCall, ExprList, ExprSubscript};
use ruff_python_semantic::ScopeKind;
use ruff_python_trivia::indentation_at_offset;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/inline-column-list",
    name: "inline-column-list",
    pack: Pack::Pandas,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Give a list of three or more column names a name before the expression that uses it.",
};

/// Check `df[["a", "b", "c"]]` and `df.loc[rows, ["a", "b", "c"]]`.
pub fn check_subscript<'a>(checker: &mut Checker<'a>, subscript: &'a ExprSubscript) {
    if !checker.is_rule_enabled(&RULE) || subscript.value.is_list_expr() {
        return;
    }
    match subscript.slice.as_ref() {
        Expr::Tuple(indexes) if !indexes.parenthesized => {
            for index in indexes {
                check_list(checker, index);
            }
        }
        index => check_list(checker, index),
    }
}

/// Check `df.groupby(["a", "b", "c"])` and `df.merge(other, on=["a", "b", "c"])`.
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return;
    };
    let method = attr.attr.as_str();
    if matches!(
        method,
        "groupby" | "sort_values" | "set_index" | "select" | "drop_duplicates"
    ) {
        for argument in &call.arguments.args {
            check_list(checker, argument);
        }
    }
    // The list in `pd.DataFrame(data, columns=[...])` defines the frame.
    if method == "DataFrame" {
        return;
    }
    for keyword in &call.arguments.keywords {
        if matches!(
            keyword.arg.as_deref(),
            Some(
                "by" | "subset"
                    | "on"
                    | "left_on"
                    | "right_on"
                    | "columns"
                    | "id_vars"
                    | "value_vars"
                    | "usecols"
            )
        ) {
            check_list(checker, &keyword.value);
        }
    }
}

fn check_list<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    let Expr::List(list) = expr else {
        return;
    };
    if list.len() < 3 || !list.iter().all(is_text) {
        return;
    }
    let fix = named_list(checker, list);
    checker.report_full(
        &RULE,
        RULE.severity,
        list.range(),
        "This list of names is written inside the expression. Give the list a name first, such as \
         output_columns, and pass the name.",
        fix,
    );
}

/// Returns `true` for a text in one piece.
fn is_text(expr: &Expr) -> bool {
    match expr {
        Expr::StringLiteral(text) => !text.value.is_implicit_concatenated(),
        Expr::FString(text) => !text.value.is_implicit_concatenated(),
        _ => false,
    }
}

/// Write `output_columns = [...]` before the statement and pass the name.
fn named_list(checker: &Checker<'_>, list: &ExprList) -> Option<Fix> {
    // An f-string can read a variable that only the expression binds.
    if !list.iter().all(Expr::is_string_literal_expr) {
        return None;
    }
    let semantic = checker.semantic();
    let scope_id = semantic.current_scope_ids().find(|id| {
        !matches!(
            semantic.scopes[*id].kind,
            ScopeKind::Lambda(_) | ScopeKind::Generator { .. }
        )
    })?;
    // A name in a class body would become an attribute of the class.
    if !matches!(
        semantic.scopes[scope_id].kind,
        ScopeKind::Module | ScopeKind::Function(_)
    ) {
        return None;
    }
    let name = std::iter::once("output_columns".to_string())
        .chain((2..100).map(|number| format!("output_columns_{number}")))
        .find(|name| semantic.is_available(name))?;
    let start = semantic.current_statement().start();
    if checker
        .indexer()
        .preceded_by_continuations(start, checker.source())
        .is_some()
    {
        return None;
    }
    let indentation = indentation_at_offset(start, checker.source())?;
    let binding = format!(
        "{name} = {}{}{indentation}",
        checker.slice(list),
        checker.stylist().line_ending().as_str()
    );
    // Two lists in one scope need two names, so they cannot get their names in the same pass.
    Some(
        Fix::unsafe_edits(
            Edit::range_replacement(name, list.range()),
            [Edit::insertion(binding, start)],
        )
        .isolate(IsolationLevel::Group(scope_id.as_u32())),
    )
}
