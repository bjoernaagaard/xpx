use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "effector/invalid-shap-backend",
    name: "invalid-shap-backend",
    pack: Pack::Effector,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Require `backend='shap'` or `backend='shapiq'` in `effector.ShapDP()`.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(backend_kw) = call.arguments.find_keyword("backend") else {
        return;
    };
    let Expr::StringLiteral(lit) = &backend_kw.value else {
        return;
    };
    if matches!(lit.value.to_str(), "shap" | "shapiq") {
        return;
    }

    let fix = Fix::unsafe_edit(Edit::range_replacement(
        "\"shap\"".to_string(),
        backend_kw.value.range(),
    ));
    checker.report_with_fix(
        &RULE,
        call.range(),
        "effector.ShapDP only accepts backend='shap' or backend='shapiq' and raises ValueError for any other backend string.",
        fix,
    );
}
