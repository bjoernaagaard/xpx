use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skrub/unfitted-keep-subsampling",
    name: "unfitted-keep-subsampling",
    pack: Pack::Skrub,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Disable subsampling retention for unfitted learners and searches.",
};

const MESSAGE: &str = "keep_subsampling=True requires fitted=True on make_learner, make_grid_search, and make_randomized_search; skrub raises ValueError when fitted is False (the default). Pass fitted=True or keep_subsampling=False.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let args = &call.arguments;
    let Some(keep) = args.find_keyword("keep_subsampling") else {
        return;
    };
    if !keep
        .value
        .as_boolean_literal_expr()
        .is_some_and(|b| b.value)
        || args.keywords.iter().any(|kw| kw.arg.is_none())
        || args
            .find_keyword("fitted")
            .is_some_and(|kw| kw.value.as_boolean_literal_expr().is_none_or(|b| b.value))
    {
        return;
    }
    let edit = Edit::range_replacement("False".to_owned(), keep.value.range());
    checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edit(edit));
}
