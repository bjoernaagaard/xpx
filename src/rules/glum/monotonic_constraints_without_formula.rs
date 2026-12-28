use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "glum/monotonic-constraints-without-formula",
    name: "monotonic-constraints-without-formula",
    pack: Pack::Glum,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Require `formula=` when passing `monotonic_constraints` to `glum` regressors.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(mc_kw) = call.arguments.find_keyword("monotonic_constraints") else {
        return;
    };
    if mc_kw.value.is_none_literal_expr() {
        return;
    }

    if call.arguments.keywords.iter().any(|kw| kw.arg.is_none()) {
        return;
    }

    if call
        .arguments
        .find_keyword("formula")
        .is_some_and(|kw| !kw.value.is_none_literal_expr())
    {
        return;
    }

    checker.report(
        &RULE,
        call.range(),
        "monotonic_constraints requires formula= in glum and raises ValueError otherwise. Pass formula= or use A_ineq= and b_ineq= for matrix inputs.",
    );
}
