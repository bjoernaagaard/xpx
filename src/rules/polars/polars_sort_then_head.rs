use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-sort-then-head",
    name: "polars-sort-then-head",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use top_k or bottom_k instead of sorting a frame for a few rows.",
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
        let Some((attr, sort)) = method(receiver) else {
            return;
        };
        if attr.attr.as_str() != "sort" {
            return;
        }
        // Sorting after an unordered operation is how a streaming query
        // defines which rows head should take (see polars-streaming-order).
        if method(&attr.value)
            .is_some_and(|(source, _)| matches!(source.attr.as_str(), "unpivot" | "join"))
            && matches!(checker.semantic().current_expression_parent(), Some(Expr::Attribute(next)) if next.attr.as_str() == "collect")
        {
            return;
        }
        let mut replacement = None;
        if let [column @ (Expr::StringLiteral(_) | Expr::List(_))] = &*sort.arguments.args
            && let [n] = &*call.arguments.args
            && call.arguments.keywords.is_empty()
            && let Some(method) = match &*sort.arguments.keywords {
                [] => Some("bottom_k"),
                [kw] if kw.arg.as_ref().is_some_and(|arg| arg == "descending")
                    && kw.value.as_boolean_literal_expr().is_some_and(|b| b.value) =>
                {
                    Some("top_k")
                }
                _ => None,
            }
        {
            if n.is_unary_op_expr() {
                return;
            }
            if !n.is_starred_expr() && !n.is_generator_expr() {
                let frame = checker.slice(range_in_parent(checker, &attr.value, attr.into()));
                let count = checker.slice(range_in_parent(checker, n, (&call.arguments).into()));
                replacement = Some(format!(
                    "{frame}.{method}({count}, by={})",
                    checker.slice(column)
                ));
            }
        }
        let Some(mut diagnostic) = frame_diagnostic(
            checker,
            &RULE,
            call.range(),
            "For a small number of rows, top_k or bottom_k can avoid a full sort. Sort the small result if its output order matters.",
            &attr.value,
            ProbeId::PolarsFrame,
        ) else {
            return;
        };
        diagnostic.fix = replacement.and_then(|text| replace_call(checker, call, text));
        checker.emit(diagnostic);
    }
}
