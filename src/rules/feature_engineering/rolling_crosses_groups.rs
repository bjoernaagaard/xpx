use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "feature-engineering/rolling-crosses-groups",
    name: "rolling-crosses-groups",
    pack: Pack::FeatureEngineering,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Keep the rolling window within the declared panel groups.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if checker.semantic().current_scope().kind.is_function()
        && checker
            .semantic()
            .current_expressions()
            .skip(1)
            .any(|expr| {
                crate::rules::pandas::method_call(expr)
                    .is_some_and(|(m, _)| matches!(m.attr.as_str(), "transform" | "apply"))
            })
    {
        return;
    }
    checker.report(&RULE, call.range(), RULE.summary);
}
