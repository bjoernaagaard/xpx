use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::parenthesized_range;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::{Ranged, TextRange};

use super::is_shap_values_call;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "shap/plot-raw-shap-values",
    name: "plot-raw-shap-values",
    pack: Pack::Shap,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass a `shap.Explanation` to waterfall and beeswarm plots, not raw `shap_values()` output.",
};

const MESSAGE: &str = "shap.plots.waterfall() and shap.plots.beeswarm() require a shap.Explanation object and raise TypeError when passed a raw array from explainer.shap_values(). Call explainer(X) to obtain an Explanation object (and slice explanation[i] for waterfall).";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let arguments = &call.arguments;
    let Some(raw) = arguments
        .find_keyword("shap_values")
        .map(|keyword| &keyword.value)
        .into_iter()
        .chain(arguments.find_positional(0))
        .find_map(raw_shap_values)
    else {
        return;
    };
    let fix = call_explainer_fix(checker, raw);
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}

/// The `explainer.shap_values(...)` call in `expr`, which is the call or one subscript of it.
fn raw_shap_values(expr: &Expr) -> Option<&ExprCall> {
    let value = match expr {
        Expr::Subscript(subscript) => &*subscript.value,
        _ => expr,
    };
    match value {
        Expr::Call(call) if is_shap_values_call(call) => Some(call),
        _ => None,
    }
}

/// Turn `explainer.shap_values(X)` into `explainer(X)`, which returns an `Explanation`.
fn call_explainer_fix(checker: &Checker<'_>, raw: &ExprCall) -> Option<Fix> {
    let Expr::Attribute(method) = &*raw.func else {
        return None;
    };
    let explainer = parenthesized_range((&*method.value).into(), method.into(), checker.tokens())
        .unwrap_or_else(|| method.value.range());
    let access = TextRange::new(explainer.end(), method.end());
    (!checker.indexer().comment_ranges().intersects(access))
        .then(|| Fix::unsafe_edit(Edit::range_deletion(access)))
}
