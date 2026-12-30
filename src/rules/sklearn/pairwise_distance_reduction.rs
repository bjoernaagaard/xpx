use ruff_python_ast::{Expr, ExprAttribute, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::int_value;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/pairwise-distance-reduction",
    name: "pairwise-distance-reduction",
    pack: Pack::Sklearn,
    severity: Severity::Info,
    fix_safety: FixSafety::None,
    summary: "Avoid materializing a large pairwise distance matrix for a reduction.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, method: &ExprAttribute) {
    let Expr::Call(producer) = &*method.value else {
        return;
    };
    if call.arguments.len() != 1
        || !call
            .arguments
            .find_argument_value("axis", 0)
            .and_then(int_value)
            .is_some_and(|axis| matches!(axis, 0 | 1))
        || producer.arguments.args.len() != 2
        || producer
            .arguments
            .args
            .iter()
            .any(|arg| arg.is_starred_expr() || arg.is_none_literal_expr())
        || !checker.resolves_unambiguously_to_module(&producer.func, "sklearn")
    {
        return;
    }
    let Some(name) = checker.semantic().resolve_qualified_name(&producer.func) else {
        return;
    };
    let is_pairwise = matches!(
        name.segments(),
        ["sklearn", "metrics", "pairwise_distances"]
            | ["sklearn", "metrics", "pairwise", "pairwise_distances"]
    );
    let is_euclidean = matches!(
        name.segments(),
        ["sklearn", "metrics", "euclidean_distances"]
            | ["sklearn", "metrics", "pairwise", "euclidean_distances"]
    );
    if !is_pairwise && !is_euclidean {
        return;
    }
    if !(producer.arguments.keywords.is_empty()
        || (is_pairwise
            && producer.arguments.keywords.len() == 1
            && producer
                .arguments
                .find_keyword("metric")
                .is_some_and(|keyword| {
                    keyword
                        .value
                        .as_string_literal_expr()
                        .is_some_and(|s| s.value.to_str() == "euclidean")
                })))
    {
        return;
    }
    let message = if method.attr.as_str() == "argmin" {
        "For large dense inputs, consider pairwise_distances_argmin with the same axis to avoid the full distance matrix. Near ties can differ."
    } else {
        "For large dense inputs, consider pairwise_distances_argmin_min(..., axis=...)[1] with the same axis to avoid the full distance matrix. Minimum values can differ, including exact zeros; dtype can also differ."
    };
    checker.report(&RULE, call.range(), message);
}
