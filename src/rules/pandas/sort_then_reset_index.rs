use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/sort-then-reset-index",
    name: "sort-then-reset-index",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Pass ignore_index=True instead of resetting the index afterwards.",
};

#[cfg(feature = "typed")]
pub(crate) use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::rules::pandas::{
        Receiver, emit_typed, grouping_method, has_comment, is_true, last_argument_end,
        lists_every_argument, method_suffix_range,
    };
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::ExprCall;
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
        let Some(reset) = call.func.as_attribute_expr() else {
            return;
        };
        if call.arguments.len() != 1
            || !call
                .arguments
                .find_keyword("drop")
                .is_some_and(|kw| is_true(&kw.value))
        {
            return;
        }
        let Some(inner) = reset.value.as_call_expr() else {
            return;
        };
        let Some(attr) = inner.func.as_attribute_expr() else {
            return;
        };
        let method = attr.attr.as_str();
        if !matches!(
            method,
            "sort_values" | "sort_index" | "dropna" | "drop_duplicates" | "explode" | "sample"
        ) || ["ignore_index", "inplace", "axis"]
            .iter()
            .any(|key| inner.arguments.find_keyword(key).is_some())
            || grouping_method(&attr.value).is_some()
        {
            return;
        }
        let Some(proof) = Receiver::infer(checker, &attr.value) else {
            return;
        };
        let safe = proof.frame() && matches!(method, "sort_values" | "sort_index" | "dropna");
        let fix = combine(checker, call, inner, safe);
        let variant = if checker.config().targets.before("pandas", "2.0") {
            RULE.bounded(None, Some("2.0"))
        } else {
            RULE.since("2.0")
        };
        emit_typed(
            checker,
            variant.replacement(&[2, 0]),
            call.range(),
            format!(
                "Pass ignore_index=True to {method} instead of calling reset_index(drop=True)."
            ),
            proof.evidence,
            fix,
        );
    }

    fn combine(
        checker: &Checker<'_>,
        call: &ExprCall,
        inner: &ExprCall,
        safe: bool,
    ) -> Option<Fix> {
        let suffix = method_suffix_range(checker, call)?;
        if has_comment(checker, suffix) || !lists_every_argument(&inner.arguments) {
            return None;
        }
        let insert = if inner.arguments.is_empty() {
            Edit::insertion(
                "ignore_index=True".into(),
                inner.arguments.inner_range().start(),
            )
        } else {
            Edit::insertion(
                ", ignore_index=True".into(),
                last_argument_end(checker, &inner.arguments)?,
            )
        };
        let delete = Edit::range_deletion(suffix);
        Some(if safe {
            Fix::safe_edits(insert, [delete])
        } else {
            Fix::unsafe_edits(insert, [delete])
        })
    }
}
