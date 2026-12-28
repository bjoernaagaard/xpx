use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymc/single-chain-or-unchecked-convergence",
    name: "single-chain-or-unchecked-convergence",
    pack: Pack::Pymc,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Require multiple chains and enabled convergence checks in PyMC sampling.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    if let Some(kw) = call.arguments.find_keyword("chains")
        && let Expr::NumberLiteral(num) = &kw.value
        && let Number::Int(int) = &num.value
        && matches!(int.as_u8(), Some(0 | 1))
    {
        let fix = Fix::unsafe_edit(Edit::range_replacement("4".to_string(), kw.value.range()));
        checker.report_with_fix(
            &RULE,
            kw.range(),
            format!(
                "chains={int} cannot compute split R-hat convergence diagnostics across independent chains. Use at least 2 chains (4 is standard)."
            ),
            fix,
        );
    }

    if let Some(kw) = call.arguments.find_keyword("compute_convergence_checks")
        && matches!(kw.value, Expr::BooleanLiteral(ref lit) if !lit.value)
    {
        let fix = Fix::unsafe_edit(Edit::range_replacement(
            "True".to_string(),
            kw.value.range(),
        ));
        checker.report_with_fix(
            &RULE,
            kw.range(),
            "compute_convergence_checks=False suppresses R-hat, ESS, and divergence warnings in PyMC. Keep convergence checks enabled so sampling failures surface immediately.",
            fix,
        );
    }
}
