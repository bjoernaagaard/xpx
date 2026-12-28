use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "glum/removed-newton-cg-solver",
    name: "removed-newton-cg-solver",
    pack: Pack::Glum,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Disallow removed `solver='newton-cg'` in `glum` regressors.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(solver_kw) = call.arguments.find_keyword("solver") else {
        return;
    };
    let Expr::StringLiteral(lit) = &solver_kw.value else {
        return;
    };
    if lit.value.to_str() != "newton-cg" {
        return;
    }

    let fix = Fix::unsafe_edit(Edit::range_replacement(
        "\"auto\"".to_string(),
        solver_kw.value.range(),
    ));
    checker.report_with_fix(
        &RULE,
        call.range(),
        "solver='newton-cg' is no longer supported in glum and raises ValueError during fit. Use solver='auto', 'irls-ls', 'irls-cd', or 'lbfgs'.",
        fix,
    );
}
