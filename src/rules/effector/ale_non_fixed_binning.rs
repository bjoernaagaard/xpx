use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprAttribute, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::effector::{effector_member, is_effector_instance};

pub static RULE: RuleMeta = RuleMeta {
    id: "effector/ale-non-fixed-binning",
    name: "ale-non-fixed-binning",
    pack: Pack::Effector,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Require fixed binning (`'fixed'` or `Fixed()`) for `effector.ALE.fit()`.",
};

const ADAPTIVE_BINNERS: &[&str] = &["DynamicProgramming", "Agglomerative", "Quantile", "Greedy"];

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, attr: &'a ExprAttribute) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    if !is_effector_instance(checker, &attr.value, &["ALE"]) {
        return;
    }

    let Some(binning_kw) = call.arguments.find_keyword("binning_method") else {
        return;
    };
    if !is_non_fixed_binning(checker, &binning_kw.value) {
        return;
    }

    let fix = Fix::unsafe_edit(Edit::range_replacement(
        "\"fixed\"".to_string(),
        binning_kw.value.range(),
    ));
    checker.report_with_fix(
        &RULE,
        call.range(),
        "effector.ALE.fit() only supports binning_method='fixed' or axis_partitioning.Fixed() and raises ValueError for adaptive binners. Use binning_method='fixed' with ALE or switch to effector.RHALE for 'dp', 'agglomerative', or 'quantile' binning.",
        fix,
    );
}

fn is_non_fixed_binning<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    match expr {
        Expr::StringLiteral(lit) => lit.value.to_str() != "fixed",
        Expr::Call(binner_call) => effector_member(checker, &binner_call.func)
            .is_some_and(|name| ADAPTIVE_BINNERS.contains(&name)),
        _ => false,
    }
}
