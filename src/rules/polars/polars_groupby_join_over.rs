use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-groupby-join-over",
    name: "polars-groupby-join-over",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use a window expression instead of joining a grouped result to its own frame.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::super::frames::{frame_diagnostic, method, replace_call};
    use super::RULE;
    use crate::checker::Checker;
    use crate::types::ProbeId;
    use ruff_python_ast::{Expr, ExprCall, comparable::ComparableExpr};
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall, receiver: &Expr) {
        let Some((agg, aggregate)) = call.arguments.args.first().and_then(method) else {
            return;
        };
        let Some((group, grouped)) = method(&agg.value) else {
            return;
        };
        if agg.attr.as_str() != "agg"
            || group.attr.as_str() != "group_by"
            || ComparableExpr::from(receiver) != ComparableExpr::from(&*group.value)
        {
            return;
        }
        let Some(mut diagnostic) = frame_diagnostic(
            checker,
            &RULE,
            call.range(),
            "A join to an aggregation of the same Polars frame can often be written as a window expression. Check the output names and how null keys should be grouped.",
            receiver,
            ProbeId::PolarsFrame,
        ) else {
            return;
        };
        if receiver.is_name_expr()
            && call.arguments.len() == 2
            && grouped.arguments.len() == 1
            && let Some(key @ Expr::StringLiteral(_)) = grouped.arguments.args.first()
            && let Some(on) = call.arguments.find_keyword("on")
            && ComparableExpr::from(key) == ComparableExpr::from(&on.value)
            && aggregate.arguments.args.is_empty()
            && let [kw] = aggregate.arguments.keywords.as_ref()
            && let Some(name) = &kw.arg
            && kw.value.is_call_expr()
        {
            diagnostic.fix = replace_call(
                checker,
                call,
                format!(
                    "{}.with_columns({name}={}.over({}))",
                    checker.slice(receiver),
                    checker.slice(&kw.value),
                    checker.slice(key)
                ),
            );
        }
        checker.emit(diagnostic);
    }
}
