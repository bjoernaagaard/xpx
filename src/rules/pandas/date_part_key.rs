use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ExprList};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{has_comment, is_repeatable_receiver, isolated_module_member, single_index};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/date-part-key",
    name: "date-part-key",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Group on one monthly `pd.Grouper` instead of a year key and a month key.",
};

/// Check a call to `groupby`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let (Expr::Attribute(groupby), Some(Expr::List(keys))) =
        (call.func.as_ref(), call.arguments.args.first())
    else {
        return;
    };
    let [Expr::Attribute(year), Expr::Attribute(month)] = keys.elts.as_slice() else {
        return;
    };
    let Expr::Attribute(dates) = year.value.as_ref() else {
        return;
    };
    if year.attr.as_str() != "year"
        || month.attr.as_str() != "month"
        || !matches!(dates.attr.as_str(), "dt" | "index")
        || ComparableExpr::from(&year.value) != ComparableExpr::from(&month.value)
    {
        return;
    }
    let fix = monthly_grouper(checker, &groupby.value, dates, keys);
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "A year and a month are two keys for one month. Group on pd.Grouper(key=..., freq=\"MS\"), \
         or on pd.Grouper(freq=\"MS\") for the index. The result has one timestamp per month and \
         also holds the months without rows.",
        fix,
    );
}

/// Replace the two keys when they come from a column or the index of the grouped frame.
fn monthly_grouper(
    checker: &Checker<'_>,
    frame: &Expr,
    dates: &ExprAttribute,
    keys: &ExprList,
) -> Option<Fix> {
    let is_frame = |expr: &Expr| ComparableExpr::from(expr) == ComparableExpr::from(frame);
    let key = if dates.attr.as_str() == "index" {
        is_frame(&dates.value).then(String::new)?
    } else {
        let (source, label) = single_index(&dates.value)?;
        // A slice or an unparenthesized walrus cannot stand after `key=`.
        (is_frame(source) && (label.is_f_string_expr() || is_repeatable_receiver(label)))
            .then(|| format!("key={}, ", checker.slice(label)))?
    };
    if has_comment(checker, keys.range()) {
        return None;
    }
    let (grouper, import) = isolated_module_member(checker, "pandas", "pd", "Grouper")?;
    Some(
        Fix::unsafe_edits(
            Edit::range_replacement(format!("{grouper}({key}freq=\"MS\")"), keys.range()),
            import.edit,
        )
        .isolate(import.isolation),
    )
}
