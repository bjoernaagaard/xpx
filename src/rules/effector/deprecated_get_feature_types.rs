use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "effector/deprecated-get-feature-types",
    name: "deprecated-get-feature-types",
    pack: Pack::Effector,
    severity: Severity::Warning,
    fix_safety: FixSafety::Safe,
    summary: "Replace deprecated `effector.utils.get_feature_types()` with `effector.ingestion.infer_feature_types()`.",
};

const MESSAGE: &str = "effector.utils.get_feature_types() is deprecated and emits a DeprecationWarning. Use effector.ingestion.infer_feature_types() instead.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    if let Some(root_name) = qualified_effector_utils_call(checker, &call.func) {
        let replacement = format!("{root_name}.ingestion.infer_feature_types");
        let fix = Fix::safe_edit(Edit::range_replacement(replacement, call.func.range()));
        checker.report_with_fix(&RULE, call.range(), MESSAGE, fix);
    } else {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}

/// Match `<effector_module>.utils.get_feature_types` where `<effector_module>` is a direct
/// module binding for `effector`, returning the local root identifier for a safe rewrite.
fn qualified_effector_utils_call<'a>(checker: &Checker<'a>, func: &'a Expr) -> Option<&'a str> {
    let Expr::Attribute(outer) = func else {
        return None;
    };
    if outer.attr.as_str() != "get_feature_types" {
        return None;
    }
    let Expr::Attribute(inner) = outer.value.as_ref() else {
        return None;
    };
    if inner.attr.as_str() != "utils" {
        return None;
    }
    let Expr::Name(root) = inner.value.as_ref() else {
        return None;
    };
    let qname = checker.semantic().resolve_qualified_name(&inner.value)?;
    (qname.segments() == ["effector"]).then_some(root.id.as_str())
}
