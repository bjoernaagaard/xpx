use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "interpret/blackbox-background-from-test",
    name: "blackbox-background-from-test",
    pack: Pack::Interpret,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Avoid passing test or holdout data as the background dataset to InterpretML blackbox explainers.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let bg_expr = if let Some(kw) = call.arguments.find_keyword("data") {
        &kw.value
    } else if call.arguments.args.len() >= 2 && !call.arguments.args[0].is_starred_expr() {
        &call.arguments.args[1]
    } else {
        return;
    };

    let Expr::Name(name) = bg_expr else {
        return;
    };
    if !is_test_or_holdout_name(name.id.as_str()) {
        return;
    }

    checker.report(
        &RULE,
        call.range(),
        format!(
            "Passing test or holdout rows ({}) as the InterpretML blackbox explainer background dataset leaks holdout distribution statistics into perturbations and baselines. Pass training background rows instead.",
            name.id
        ),
    );
}

fn is_test_or_holdout_name(name: &str) -> bool {
    const EXCLUDED: &[&str] = &["train", "trn", "fit", "val", "dev", "bg", "background"];
    let lower = name.to_ascii_lowercase();
    if EXCLUDED.iter().any(|word| lower.contains(word)) {
        return false;
    }
    if lower.starts_with("xtest") || lower.starts_with("x_test") {
        return true;
    }
    lower
        .split('_')
        .any(|part| matches!(part, "test" | "holdout"))
}
