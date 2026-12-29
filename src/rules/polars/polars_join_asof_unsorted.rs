use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-join-asof-unsorted",
    name: "polars-join-asof-unsorted",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Enable the sortedness check on as-of joins.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::super::frames::frame_diagnostic;
    use super::RULE;
    use crate::checker::Checker;
    use crate::types::ProbeId;
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{Expr, ExprCall};
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall, receiver: &Expr) {
        let Some(keyword) = call.arguments.find_keyword("check_sortedness") else {
            return;
        };
        if keyword
            .value
            .as_boolean_literal_expr()
            .is_none_or(|b| b.value)
        {
            return;
        }
        let range = keyword.value.range();
        let Some(mut diagnostic) = frame_diagnostic(
            checker,
            &RULE,
            range,
            "An as-of join needs ascending join keys. Check that each input is sorted by the join key within each group.",
            receiver,
            ProbeId::PolarsFrame,
        ) else {
            return;
        };
        diagnostic.fix = Some(Fix::unsafe_edit(Edit::range_replacement(
            "True".into(),
            range,
        )));
        checker.emit(diagnostic);
    }
}
