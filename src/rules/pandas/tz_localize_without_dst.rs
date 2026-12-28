use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{append_argument, lists_every_argument};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/tz-localize-without-dst",
    name: "tz-localize-without-dst",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Tell `tz_localize` what repeated and skipped local times become.",
};

/// Check `df["time"].dt.tz_localize("Europe/Copenhagen")`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(localize) = call.func.as_ref() else {
        return;
    };
    let arguments = &call.arguments;
    // A third positional argument can be `nonexistent`.
    if arguments.args.len() > 2
        || !arguments
            .find_argument_value("tz", 0)
            .is_some_and(can_change_offset)
        || is_checked_constructor(&localize.value)
    {
        return;
    }
    let missing: Vec<&str> = [
        ("ambiguous", "ambiguous=\"infer\""),
        ("nonexistent", "nonexistent=\"shift_forward\""),
    ]
    .into_iter()
    .filter(|(name, _)| arguments.find_keyword(name).is_none())
    .map(|(_, argument)| argument)
    .collect();
    if missing.is_empty() {
        return;
    }
    // The second positional argument is `ambiguous` or `axis`, depending on the object.
    let fix = (arguments.args.len() < 2 && lists_every_argument(arguments))
        .then(|| append_argument(checker, arguments, &missing.join(", ")))
        .flatten();
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "tz_localize raises for a time that repeats when the clocks go back unless ambiguous= is \
         set, and for a time that is skipped when they go forward unless nonexistent= is set. Pass \
         both to say what those times become.",
        fix,
    );
}

/// Returns `false` for UTC, GMT, a zone below `Etc/` and an offset such as `"+01:00"`, and for a
/// zone that is not a text here.
fn can_change_offset(zone: &Expr) -> bool {
    let zone = match zone {
        Expr::StringLiteral(zone) => zone.value.to_str().to_ascii_lowercase(),
        Expr::FString(_) => return true,
        _ => return false,
    };
    !(matches!(zone.as_str(), "utc" | "gmt" | "z") || zone.starts_with("etc/") || is_offset(&zone))
}

/// `+01:00` or `-0530`.
fn is_offset(zone: &str) -> bool {
    let digits = match zone.as_bytes() {
        [b'+' | b'-', h1, h2, b':', m1, m2] | [b'+' | b'-', h1, h2, m1, m2] => [h1, h2, m1, m2],
        _ => return false,
    };
    digits.into_iter().all(u8::is_ascii_digit)
}

/// `pd.date_range(...)` and `pd.Timestamp(...)`, whose times stand in the code.
fn is_checked_constructor(expr: &Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    let name = match call.func.as_ref() {
        Expr::Name(name) => name.id.as_str(),
        Expr::Attribute(attr) => attr.attr.as_str(),
        _ => return false,
    };
    matches!(name, "date_range" | "bdate_range" | "Timestamp")
}
