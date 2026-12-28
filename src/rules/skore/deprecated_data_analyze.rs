use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprAttribute, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skore/deprecated-data-analyze",
    name: "deprecated-data-analyze",
    pack: Pack::Skore,
    severity: Severity::Warning,
    fix_safety: FixSafety::Safe,
    summary: "Replace deprecated `data.analyze()` with `data.summarize()` in skore.",
};

const MESSAGE: &str = "data.analyze() is deprecated in skore and emits a FutureWarning. Call data.summarize() instead.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, attr: &'a ExprAttribute) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Expr::Attribute(inner) = attr.value.as_ref() else {
        return;
    };
    if inner.attr.as_str() != "data" {
        return;
    }

    let unrelated_receiver = is_known_non_skore_expr(checker, &inner.value)
        || checker.all_assignments_match(&inner.value, |rhs| is_known_non_skore_expr(checker, rhs));
    let fix = (!unrelated_receiver).then(|| {
        Fix::safe_edit(Edit::range_replacement(
            "summarize".to_string(),
            attr.attr.range(),
        ))
    });
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}

fn is_known_non_skore_expr(checker: &Checker<'_>, expr: &Expr) -> bool {
    let target = match expr {
        Expr::Call(call) => call.func.as_ref(),
        other => other,
    };
    checker
        .semantic()
        .resolve_qualified_name(target)
        .is_some_and(|q| q.segments().first().copied() != Some("skore"))
}
