use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::feature_engine::{is_string_literal, set_keyword_edit};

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
    if call.arguments.keywords.iter().any(|kw| kw.arg.is_none()) {
        return;
    }
    if let Some(fill_kw) = call.arguments.find_keyword("fill_value")
        && !fill_kw.value.is_none_literal_expr()
    {
        return;
    }

    let message = "DecisionTreeEncoder(unseen='encode') requires a numeric fill_value= and raises ValueError when fill_value is None. Pass a numeric fill_value= or set unseen='ignore'.";
    if let Some(edit) = set_keyword_edit(checker, &call.arguments, "fill_value", "0") {
        checker.report_with_fix(&RULE, call.range(), message, Fix::unsafe_edit(edit));
    } else {
        checker.report(&RULE, call.range(), message);
    }
}
