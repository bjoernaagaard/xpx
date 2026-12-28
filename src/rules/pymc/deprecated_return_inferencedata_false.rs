use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymc/deprecated-return-inferencedata-false",
    name: "deprecated-return-inferencedata-false",
    pack: Pack::Pymc,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Disallow deprecated `return_inferencedata=False` on PyMC sampling calls.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(kw) = call.arguments.find_keyword("return_inferencedata") else {
        return;
    };

    if matches!(kw.value, Expr::BooleanLiteral(ref lit) if !lit.value) {
        let fix = Fix::unsafe_edit(Edit::range_replacement(
            "True".to_string(),
            kw.value.range(),
        ));
        checker.report_with_fix(
            &RULE,
            kw.range(),
            "return_inferencedata=False is deprecated in PyMC 6 and raises with nutpie, numpyro, and blackjax samplers. Keep the default DataTree output (return_inferencedata=True).",
            fix,
        );
    }
}
