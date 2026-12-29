use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-list-get-oob",
    name: "polars-list-get-oob",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Specify how list.get should handle out-of-bounds indices.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::rules::arch::{append_keyword, has_keyword_unpacking};
    use crate::rules::polars::typed::{ELEMENT, instances};
    use ruff_diagnostics::Fix;
    use ruff_python_ast::{Expr, ExprCall};
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall, namespace: &Expr) {
        let Expr::Attribute(list) = namespace else {
            return;
        };
        if list.attr.as_str() != "list"
            || call.arguments.find_keyword("null_on_oob").is_some()
            || has_keyword_unpacking(&call.arguments)
        {
            return;
        }
        let Some(evidence) = instances(checker, &list.value, ELEMENT) else {
            return;
        };
        let mut diagnostic = checker.diagnostic(
            &RULE,
            call.range(),
            "Polars raises ComputeError for an out-of-bounds list offset. Pass null_on_oob=True when shorter lists are expected.",
        );
        diagnostic.evidence = evidence;
        if !checker
            .indexer()
            .comment_ranges()
            .intersects(call.arguments.range())
        {
            diagnostic.fix =
                append_keyword(checker, &call.arguments, "null_on_oob=True").map(Fix::unsafe_edit);
        }
        checker.emit(diagnostic);
    }
}
