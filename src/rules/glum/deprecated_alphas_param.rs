use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "glum/deprecated-alphas-param",
    name: "deprecated-alphas-param",
    pack: Pack::Glum,
    severity: Severity::Warning,
    fix_safety: FixSafety::Safe,
    summary: "Use `alpha=` instead of deprecated `alphas=` on `GeneralizedLinearRegressor`.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    if call.arguments.find_keyword("alpha").is_some() {
        return;
    }

    let Some(alphas_kw) = call.arguments.find_keyword("alphas") else {
        return;
    };
    let Some(arg_ident) = &alphas_kw.arg else {
        return;
    };

    let has_kw_unpacking = call.arguments.keywords.iter().any(|k| k.arg.is_none());
    let message = "alphas= is deprecated on GeneralizedLinearRegressor and emits a DeprecationWarning. Pass alpha= instead.";
    if has_kw_unpacking {
        checker.report(&RULE, alphas_kw.range(), message);
        return;
    }

    let fix = Fix::safe_edit(Edit::range_replacement(
        "alpha".to_string(),
        arg_ident.range(),
    ));
    checker.report_with_fix(&RULE, alphas_kw.range(), message, fix);
}
