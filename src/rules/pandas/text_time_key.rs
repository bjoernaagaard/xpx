use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{chain_replacement, formatted_dates};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/text-time-key",
    name: "text-time-key",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Group on a period or a rounded time instead of on dates formatted as text.",
};

/// Check a call to `strftime` in the arguments of `groupby`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let mut around = checker.semantic().current_expressions();
    let Some((strftime, format)) = around.next().and_then(formatted_dates) else {
        return;
    };
    let is_group_key = around.any(|outer| {
        matches!(
            outer,
            Expr::Call(outer) if outer.arguments.range().contains_range(call.range())
                && matches!(outer.func.as_ref(), Expr::Attribute(attr) if attr.attr.as_str() == "groupby")
        )
    });
    drop(around);
    if !is_group_key {
        return;
    }
    let rounded = match format {
        Expr::StringLiteral(format) => match format.value.to_str() {
            "%Y" => Some("to_period(\"Y\")"),
            "%Y-%m" => Some("to_period(\"M\")"),
            "%Y-%m-%d" => Some("floor(\"D\")"),
            "%Y-%m-%d %H" | "%Y-%m-%d %H:00" => Some("floor(\"h\")"),
            "%Y-%m-%d %H:%M" => Some("floor(\"min\")"),
            _ => None,
        },
        _ => None,
    };
    let fix = rounded
        .and_then(|rounded| chain_replacement(checker, strftime, call.end(), rounded.to_string()));
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "Grouping on formatted text is slow. Group on dt.to_period(\"M\") or dt.floor(\"h\") \
         instead. On a column with a time zone to_period drops the zone and warns, so group on \
         pd.Grouper(key=..., freq=\"MS\") there.",
        fix,
    );
}
