use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-collect-then-lazy",
    name: "polars-collect-then-lazy",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Keep consecutive lazy operations in one query plan.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::super::frames::{frame_diagnostic, method, replace_call};
    use super::RULE;
    use crate::checker::Checker;
    use crate::edits::range_in_parent;
    use crate::types::ProbeId;
    use ruff_python_ast::{Expr, ExprCall};
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall, receiver: &Expr) {
        let Some((attr, collect)) = method(receiver) else {
            return;
        };
        if attr.attr.as_str() != "collect" || !call.arguments.is_empty() {
            return;
        }
        let Some(mut diagnostic) = frame_diagnostic(
            checker,
            &RULE,
            call.range(),
            "Collect executes this query before lazy starts a new plan. Keep the operations in one plan when they can run together.",
            &attr.value,
            ProbeId::PolarsLazyFrame,
        ) else {
            return;
        };
        if collect.arguments.is_empty() {
            let plan = range_in_parent(checker, &attr.value, attr.into());
            diagnostic.fix = replace_call(checker, call, checker.slice(plan).into());
        }
        checker.emit(diagnostic);
    }
}
