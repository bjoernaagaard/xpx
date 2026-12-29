use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{ArgOrKeyword, Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-dataframe-orient",
    name: "polars-dataframe-orient",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Require explicit orientation for nested lists with a list schema.",
};

const MESSAGE: &str = "Nested list data can fit both DataFrame orientations. Set orient explicitly so the values land in the intended columns.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    let Some(rows) = args.find_positional(0).and_then(Expr::as_list_expr) else {
        return;
    };
    let Some(schema) = args.find_keyword("schema") else {
        return;
    };
    if !schema.value.is_list_expr()
        || rows.elts.is_empty()
        || !rows.elts.iter().all(Expr::is_list_expr)
        || args.find_keyword("orient").is_some()
        || args.iter_source_order().any(ArgOrKeyword::is_variadic)
    {
        return;
    }
    let edit = Edit::insertion(r#", orient="row""#.into(), schema.end());
    checker.report_fact(
        &RULE,
        call.range(),
        MESSAGE,
        Some(Fix::unsafe_edit(edit)),
        Evidence::note(rows.range(), "Data is a nonempty list of lists"),
    );
}
