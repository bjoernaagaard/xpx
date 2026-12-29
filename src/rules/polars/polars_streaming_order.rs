use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-streaming-order",
    name: "polars-streaming-order",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Sort a streaming query before taking a positional slice.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::super::frames::{frame_diagnostic, has_option, method};
    use super::RULE;
    use crate::checker::Checker;
    use crate::types::ProbeId;
    use ruff_python_ast::{Expr, ExprCall};
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall, receiver: &Expr) {
        let Some((head, _)) = method(receiver) else {
            return;
        };
        let Some((attr, source)) = method(&head.value) else {
            return;
        };
        let variant = RULE.since("2.0");
        if head.attr.as_str() != "head"
            || !matches!(attr.attr.as_str(), "unpivot" | "join")
            || has_option(&source.arguments, &["maintain_order"])
            || has_option(&call.arguments, &["engine"])
            || !checker.config().targets.get("polars").map_or_else(
                || checker.targets_since("polars", &[2, 0]),
                |target| variant.active_at(target),
            )
        {
            return;
        }
        if let Some(diagnostic) = frame_diagnostic(
            checker,
            &RULE,
            call.range(),
            "Polars 2.0 made streaming the default for lazy queries. Sort on the keys that define the required order before taking a positional slice.",
            &attr.value,
            ProbeId::PolarsLazyFrame,
        ) {
            checker.emit_variant(diagnostic, variant);
        }
    }
}
