use ruff_python_ast::Expr;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{Rewrite, ValueCallback, report_rewrite};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/apply-date-part",
    name: "apply-date-part",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Read a date part through `.dt` on the whole column instead of once per value.",
};

pub(super) fn check<'a>(checker: &mut Checker<'a>, site: &ValueCallback<'a>) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(lambda) = site.lambda else {
        return;
    };
    let Expr::Attribute(attr) = lambda.body else {
        return;
    };
    let part = attr.attr.as_str();
    if !lambda.is_parameter(&attr.value) || !is_date_part(part) {
        return;
    }
    let text = format!("{}.{part}", site.date_accessor(checker));
    let message = format!("Use {text} instead of a Python function per value.");
    report_rewrite(
        checker,
        &RULE,
        site.call,
        message,
        Some(Rewrite::from(text)),
    );
}

fn is_date_part(part: &str) -> bool {
    matches!(
        part,
        "year"
            | "month"
            | "day"
            | "hour"
            | "minute"
            | "second"
            | "quarter"
            | "dayofweek"
            | "day_of_week"
            | "dayofyear"
            | "day_of_year"
            | "days"
            | "seconds"
    )
}
