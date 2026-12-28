use ruff_python_ast::{CmpOp, Expr, ExprSubscript, Number};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{RowSelection, is_repeatable, replacement};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/index-year-mask",
    name: "index-year-mask",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Select a year with a label, such as `df.loc[\"2023\"]`, instead of an index mask.",
};

/// Check `df[df.index.year == 2023]`.
pub fn check<'a>(checker: &mut Checker<'a>, subscript: &'a ExprSubscript) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(selection) = RowSelection::from_subscript(subscript) else {
        return;
    };
    let Expr::Compare(test) = selection.mask else {
        return;
    };
    let Some((tested, CmpOp::Eq, Expr::NumberLiteral(year))) = test.as_single() else {
        return;
    };
    let Number::Int(value) = &year.value else {
        return;
    };
    if selection.index_part(tested) != Some("year") {
        return;
    }
    let text = format!("{}.loc[\"{value}\"]", selection.frame_source(checker));
    let message = format!(
        "On a DatetimeIndex, a label selects the year without a mask over every row. Write {text}."
    );
    // pandas reads a text with another number of digits as something else than a year.
    let is_year_label = value
        .as_u16()
        .is_some_and(|year| (1000..=9999).contains(&year));
    let fix = (is_year_label && is_repeatable(selection.frame))
        .then(|| replacement(checker, subscript.range(), text))
        .flatten();
    checker.report_full(&RULE, RULE.severity, subscript.range(), message, fix);
}
