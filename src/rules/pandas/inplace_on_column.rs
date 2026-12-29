use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::is_const_true;
use ruff_python_ast::{Arguments, Expr, ExprSubscript, Keyword, StmtExpr};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{has_bare_line_break, has_comment, is_dict_name, is_repeatable, method_call};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/inplace-on-column",
    name: "inplace-on-column",
    pack: Pack::Pandas,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Assign the result back, because `inplace=True` on a column changes a copy.",
};

/// Check the statement `df["a"].fillna(0, inplace=True)`.
pub fn check<'a>(checker: &mut Checker<'a>, statement: &'a StmtExpr) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some((attr, arguments)) = method_call(&statement.value) else {
        return;
    };
    let (Expr::Subscript(selection), Some(inplace)) =
        (attr.value.as_ref(), arguments.find_keyword("inplace"))
    else {
        return;
    };
    if !is_const_true(&inplace.value)
        || !is_selection(selection)
        || is_dict_name(checker, &selection.value)
    {
        return;
    }
    let source = checker.slice(selection);
    let message = format!(
        "An inplace call on a selected column changes a copy under copy-on-write, so the frame \
         keeps its old values. Assign the result back, as in {source} = {source}.{}(...).",
        attr.attr.as_str()
    );
    let fix = assigned_back(checker, statement, &attr.value, arguments, inplace);
    checker.report_full(&RULE, RULE.severity, statement.value.range(), message, fix);
}

/// Returns `true` for `df["a"]`, `df[["a", "b"]]`, `df[column]`, `df.loc[...]` and `df.iloc[...]`.
pub(super) fn is_selection(subscript: &ExprSubscript) -> bool {
    let is_label = |index: &Expr| {
        matches!(
            index,
            Expr::StringLiteral(_) | Expr::FString(_) | Expr::List(_) | Expr::Name(_)
        )
    };
    let has_label = match subscript.slice.as_ref() {
        Expr::Tuple(indexes) if !indexes.parenthesized => indexes.iter().any(is_label),
        index => is_label(index),
    };
    has_label
        || matches!(
            subscript.value.as_ref(),
            Expr::Attribute(attr) if matches!(attr.attr.as_str(), "loc" | "iloc")
        )
}

/// `df["a"] = df["a"].fillna(0)`.
fn assigned_back(
    checker: &Checker<'_>,
    statement: &StmtExpr,
    selection: &Expr,
    arguments: &Arguments,
    inplace: &Keyword,
) -> Option<Fix> {
    // The target stands outside the parentheses that a call over several lines has around it.
    if !is_repeatable(selection)
        || has_bare_line_break(checker, selection)
        || has_comment(checker, selection.range())
    {
        return None;
    }
    let removal = remove_keyword_argument(arguments, inplace, checker.tokens(), checker.source())?;
    let target = format!("{} = ", checker.slice(selection));
    Some(Fix::unsafe_edits(
        Edit::insertion(target, statement.start()),
        [removal],
    ))
}
