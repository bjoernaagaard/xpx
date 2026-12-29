use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-join-without-validate",
    name: "polars-join-without-validate",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Specify join cardinality unless the necessary keys are known unique.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::super::frames::{frame_diagnostic, has_option};
    use super::RULE;
    use crate::checker::Checker;
    use crate::types::ProbeId;
    use crate::types::key_provenance::polars_join_cannot_repeat_rows;
    use ruff_python_ast::{Expr, ExprCall, Stmt};
    use ruff_text_size::Ranged;

    pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, receiver: &'a Expr) {
        let args = &call.arguments;
        if !["on", "left_on", "right_on"]
            .iter()
            .any(|name| args.find_keyword(name).is_some())
            || has_option(args, &["validate", "join_nulls"])
            || args
                .find_keyword("how")
                .and_then(|kw| kw.value.as_string_literal_expr())
                .is_some_and(|how| matches!(how.value.to_str(), "cross" | "semi" | "anti"))
        {
            return;
        }
        let Some(diagnostic) = frame_diagnostic(
            checker,
            &RULE,
            call.range(),
            "A Polars join allows duplicate keys on either side by default. Pass validate when the keys should be unique on one or both sides.",
            receiver,
            ProbeId::PolarsFrame,
        ) else {
            return;
        };
        let Some(facts) = checker.facts() else { return };
        let allow_guards = !checker
            .semantic()
            .current_statements()
            .any(|stmt| matches!(stmt, Stmt::With(_) | Stmt::Try(_)));
        if !polars_join_cannot_repeat_rows(facts, call, allow_guards) {
            checker.emit(diagnostic);
        }
    }
}
