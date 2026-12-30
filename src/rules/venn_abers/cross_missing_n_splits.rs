use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::set_keyword_value;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "venn_abers/cross-missing-n-splits",
    name: "cross-missing-n-splits",
    pack: Pack::VennAbers,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Require `n_splits` when constructing Cross Venn-Abers (`inductive=False`).",
};

const MESSAGE: &str = "Cross Venn-Abers (inductive=False) defaults n_splits=None and raises Exception(\"For Cross Venn-ABERS please provide n_splits\") at fit time. Pass an integer n_splits >= 2 (for example n_splits=5).";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) || has_keyword_unpacking(&call.arguments) {
        return;
    }

    let Some(inductive_kw) = call.arguments.find_keyword("inductive") else {
        return;
    };
    if !matches!(&inductive_kw.value, Expr::BooleanLiteral(b) if !b.value) {
        return;
    }

    if call
        .arguments
        .find_keyword("n_splits")
        .is_some_and(|kw| !kw.value.is_none_literal_expr())
    {
        return;
    }

    if let Some(edit) = set_keyword_value(checker, &call.arguments, "n_splits", "5") {
        checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edit(edit));
    } else {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}
