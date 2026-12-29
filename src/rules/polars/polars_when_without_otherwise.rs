use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-when-without-otherwise",
    name: "polars-when-without-otherwise",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Make the null default explicit on incomplete Polars when expressions.",
};

const MESSAGE: &str = "Polars returns null for unmatched rows when then has no otherwise. Supply otherwise if those rows need a value.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, receiver: &Expr) {
    let Some(when) = receiver.as_call_expr() else {
        return;
    };
    if !super::is_polars(checker, &when.func, "when") {
        return;
    }
    // An assigned expression can be completed in a later statement.
    let semantic = checker.semantic();
    let continued = matches!(semantic.current_expression_parent(),
        Some(Expr::Attribute(attr)) if matches!(attr.attr.as_str(), "otherwise" | "when")
            && attr.value.range() == call.range());
    if continued
        || matches!(
            semantic.current_statement(),
            Stmt::Assign(_) | Stmt::AnnAssign(_)
        )
    {
        return;
    }
    let edit = Edit::insertion(".otherwise(None)".into(), call.end());
    checker.report_fact(
        &RULE,
        call.range(),
        MESSAGE,
        Some(Fix::unsafe_edit(edit)),
        Evidence::note(when.func.range(), "Resolves to polars.when"),
    );
}
