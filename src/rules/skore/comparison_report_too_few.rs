use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::skore::positional_arg;

pub static RULE: RuleMeta = RuleMeta {
    id: "skore/comparison-report-too-few",
    name: "comparison-report-too-few",
    pack: Pack::Skore,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Require at least two reports in `ComparisonReport` and `skore.compare`.",
};

const MESSAGE: &str = "ComparisonReport and skore.compare require at least 2 reports and raise ValueError when given 0 or 1 report. Pass two or more reports to compare.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let reports_expr = call
        .arguments
        .find_keyword("reports")
        .map(|kw| &kw.value)
        .or_else(|| positional_arg(&call.arguments, 0));

    let Some(expr) = reports_expr else {
        return;
    };

    if is_fewer_than_two(expr) {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}

fn is_fewer_than_two(expr: &Expr) -> bool {
    match expr {
        Expr::List(list) => list.elts.len() < 2 && !list.elts.iter().any(Expr::is_starred_expr),
        Expr::Dict(dict) => {
            dict.items.len() < 2 && !dict.items.iter().any(|item| item.key.is_none())
        }
        _ => false,
    }
}
