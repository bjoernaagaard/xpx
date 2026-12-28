use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprAttribute};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/object-dates",
    name: "object-dates",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Keep datetime64 with `dt.normalize()` instead of the Python objects of `dt.date`.",
};

/// Check `df["d"].dt.date` and `df["d"].dt.time`.
pub fn check<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
    if !checker.is_rule_enabled(&RULE) || !attr.ctx.is_load() {
        return;
    }
    let part = attr.attr.as_str();
    let is_date_part = matches!(part, "date" | "time")
        && matches!(attr.value.as_ref(), Expr::Attribute(dt) if dt.attr.as_str() == "dt");
    if !is_date_part {
        return;
    }
    match checker.semantic().current_expression_parent() {
        // A comparison of datetime64 with a Python date raises TypeError.
        Some(Expr::Compare(_)) => return,
        // `pl.col("d").dt.date()` is polars.
        Some(Expr::Call(call)) if call.func.range() == attr.range() => return,
        _ => {}
    }
    // `normalize` drops the time of day, so it cannot replace `dt.time`.
    let fix = (part == "date").then(|| {
        Fix::unsafe_edit(Edit::range_replacement(
            "normalize()".to_string(),
            attr.attr.range(),
        ))
    });
    let message = format!(
        "dt.{part} makes a column of Python objects. Use dt.normalize() or dt.floor(\"D\") to keep \
         datetime64, and compare the result with a pd.Timestamp, not a date."
    );
    checker.report_full(&RULE, RULE.severity, attr.range(), message, fix);
}
