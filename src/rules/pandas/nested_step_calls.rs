use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/nested-step-calls",
    name: "nested-step-calls",
    pack: Pack::Pandas,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Write nested frame transformations in execution order with pipe.",
};

#[cfg(feature = "typed")]
pub(crate) use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::rules::pandas::{Receiver, direct_frame, emit_typed, has_comment, single_argument};
    use ruff_diagnostics::Fix;
    use ruff_python_ast::{Expr, ExprCall};
    use ruff_text_size::Ranged;

    use crate::edits::expression_edit;

    pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
        let Some((last, middle)) = step(call) else {
            return;
        };
        let Some((second, inner)) = middle.as_call_expr().and_then(step) else {
            return;
        };
        let Some((first, frame)) = inner.as_call_expr().and_then(step) else {
            return;
        };
        let Some(proof) = Receiver::infer(checker, frame) else {
            return;
        };
        if !proof.frame() || !direct_frame(checker, frame) {
            return;
        }
        let source = checker.slice(frame);
        let fix = (!has_comment(checker, call.range())).then(|| {
            Fix::unsafe_edit(expression_edit(
                checker,
                call.range(),
                format!("{source}.pipe({first}).pipe({second}).pipe({last})"),
            ))
        });
        emit_typed(
            checker,
            &RULE,
            call.range(),
            format!("Write these calls in execution order with pipe, starting with {first}."),
            proof.evidence,
            fix,
        );
    }

    fn step(call: &ExprCall) -> Option<(&str, &Expr)> {
        let name = call.func.as_name_expr()?.id.as_str();
        if matches!(
            name,
            "abs"
                | "all"
                | "any"
                | "bool"
                | "bytes"
                | "dict"
                | "enumerate"
                | "filter"
                | "float"
                | "frozenset"
                | "id"
                | "int"
                | "iter"
                | "len"
                | "list"
                | "map"
                | "max"
                | "min"
                | "next"
                | "print"
                | "range"
                | "repr"
                | "reversed"
                | "round"
                | "set"
                | "sorted"
                | "str"
                | "sum"
                | "tuple"
                | "type"
                | "zip"
                | "display"
                | "hash"
                | "isinstance"
        ) {
            return None;
        }
        Some((name, single_argument(call)?))
    }
}
