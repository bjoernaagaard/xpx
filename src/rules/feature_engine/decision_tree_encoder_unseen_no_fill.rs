use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::append_keyword_without_comments;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::feature_engine::is_string_literal;
use crate::rules::has_keyword_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "feature_engine/decision-tree-encoder-unseen-no-fill",
    name: "decision-tree-encoder-unseen-no-fill",
    pack: Pack::FeatureEngine,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Require numeric `fill_value=` when `DecisionTreeEncoder(unseen='encode')`.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(unseen_kw) = call.arguments.find_keyword("unseen") else {
        return;
    };
    if !is_string_literal(&unseen_kw.value, "encode") {
        return;
    }
    if has_keyword_unpacking(&call.arguments) {
        return;
    }
    let edit = match call.arguments.find_keyword("fill_value") {
        Some(kw) if kw.value.is_none_literal_expr() => {
            Some(Edit::range_replacement("0".into(), kw.value.range()))
        }
        Some(_) => return,
        None => append_keyword_without_comments(checker, &call.arguments, "fill_value=0"),
    };

    let message = "DecisionTreeEncoder(unseen='encode') requires a numeric fill_value= and raises ValueError when fill_value is None. Pass a numeric fill_value= or set unseen='ignore'.";
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        message,
        edit.map(Fix::unsafe_edit),
    );
}
