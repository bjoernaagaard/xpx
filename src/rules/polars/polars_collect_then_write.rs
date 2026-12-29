use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-collect-then-write",
    name: "polars-collect-then-write",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Write a lazy query directly with a streaming sink.",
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
    use ruff_python_ast::{ExprAttribute, ExprCall};
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall, write: &ExprAttribute) {
        let Some((attr, collect)) = method(&write.value) else {
            return;
        };
        if attr.attr.as_str() != "collect" {
            return;
        }
        let Some(mut diagnostic) = frame_diagnostic(
            checker,
            &RULE,
            call.range(),
            "Collect builds a DataFrame before writing. Use a matching sink when only the file is needed.",
            &attr.value,
            ProbeId::PolarsLazyFrame,
        ) else {
            return;
        };
        if collect.arguments.is_empty()
            && let Some(suffix) = write.attr.as_str().strip_prefix("write_")
        {
            let plan = checker.slice(range_in_parent(checker, &attr.value, attr.into()));
            diagnostic.fix = replace_call(
                checker,
                call,
                format!("{plan}.sink_{suffix}{}", checker.slice(&call.arguments)),
            );
        }
        checker.emit(diagnostic);
    }
}
