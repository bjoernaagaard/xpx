use super::numpy_attr;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/mergesort-kind",
    name: "mergesort-kind",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Prefer the stable sorting kind over its legacy mergesort spelling.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(func) = call.func.as_attribute_expr() else {
        return;
    };
    let Some(kind) = call.arguments.find_keyword("kind") else {
        return;
    };
    if !matches!(checker.slice(&kind.value), "'mergesort'" | "\"mergesort\"") {
        return;
    }
    let edit = Edit::range_replacement("\"stable\"".to_owned(), kind.value.range());
    let fix = if numpy_attr(checker, &call.func).is_some() {
        Fix::safe_edit(edit)
    } else {
        let receiver = checker.slice(&*func.value);
        if matches!(
            receiver.strip_suffix(".numpy").unwrap_or(receiver),
            "np" | "numpy"
                | "jnp"
                | "jax"
                | "cp"
                | "cupy"
                | "torch"
                | "tf"
                | "da"
                | "dask"
                | "xp"
                | "mx"
                | "sparse"
        ) {
            return;
        }
        Fix::unsafe_edit(edit)
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        kind.range(),
        "Use kind=\"stable\". NumPy keeps kind=\"mergesort\" for backwards compatibility.",
        Some(fix),
    );
}
