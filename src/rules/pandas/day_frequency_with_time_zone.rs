use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Expr, ExprBinOp, ExprCall, Operator};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    has_comment, is_arithmetic, is_pandas_function, is_repeatable_receiver, isolated_module_member,
    qualified_in, range_in_parent, replacement,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/day-frequency-with-time-zone",
    name: "day-frequency-with-time-zone",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Write `\"24h\"` for 24 hours, because `\"D\"` is a calendar day on pandas 3.",
};

struct Finding {
    range: TextRange,
    message: String,
    fix: Option<Fix>,
}

/// Check a call, or a sum or difference with a day offset.
pub fn check<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let findings = match expr {
        Expr::BinOp(binary) => day_offset(checker, binary).into_iter().collect(),
        Expr::Call(call) => match call.func.as_ref() {
            Expr::Attribute(attr) if matches!(attr.attr.as_str(), "shift" | "pct_change") => {
                shift_frequency(checker, call).into_iter().collect()
            }
            _ => moved_bins(checker, call),
        },
        _ => return,
    };
    if findings.is_empty() || !names_time_zone(checker) {
        return;
    }
    for Finding {
        range,
        message,
        fix,
    } in findings
    {
        checker.report_full(&RULE, RULE.severity, range, message, fix);
    }
}

/// Returns `true` if the code holds `tz_localize`, `tz_convert`, `tz=` or `utc=True`.
///
/// Whether an index has a time zone is not visible here, so a file without any of these stays
/// quiet.
fn names_time_zone(checker: &Checker<'_>) -> bool {
    let mut before = ("", "");
    checker
        .tokens()
        .iter()
        .filter(|token| {
            !matches!(
                token.kind(),
                TokenKind::NonLogicalNewline | TokenKind::Comment
            )
        })
        .any(|token| {
            let text = checker.slice(token.range());
            let is_found = match token.kind() {
                TokenKind::Identifier => matches!(text, "tz_localize" | "tz_convert"),
                TokenKind::Equal => before.1 == "tz",
                TokenKind::True => before == ("utc", "="),
                _ => false,
            };
            before = (before.1, text);
            is_found
        })
}

/// The count in `"D"`, `"1D"` or `"7D"`, which is empty for `"D"`.
fn day_count(expr: &Expr) -> Option<&str> {
    let Expr::StringLiteral(frequency) = expr else {
        return None;
    };
    frequency
        .value
        .to_str()
        .strip_suffix('D')
        .filter(|count| count.bytes().all(|byte| byte.is_ascii_digit()))
}

/// `ts.shift(freq="D")`, `ts.shift(1, "D")` or `ts.pct_change(freq="D")`.
fn shift_frequency(checker: &Checker<'_>, call: &ExprCall) -> Option<Finding> {
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return None;
    };
    let frequency = if attr.attr.as_str() == "shift" {
        call.arguments.find_argument_value("freq", 1)?
    } else {
        &call.arguments.find_keyword("freq")?.value
    };
    let count = day_count(frequency)?;
    // `"D"` is right for a PeriodIndex of days, which only its name can show.
    if checker
        .slice(call.func.as_ref())
        .to_ascii_lowercase()
        .contains("period")
    {
        return None;
    }
    let is_one_day = matches!(count, "" | "1");
    let advice = if is_one_day {
        "Write \"24h\" to keep 24 hours."
    } else {
        "Write the hours, such as \"48h\" for \"2D\"."
    };
    Some(Finding {
        range: frequency.range(),
        message: format!(
            "On pandas 3 \"D\" is a calendar day, so on an index with a time zone this raises \
             ValueError when a shifted time falls in a daylight saving change. On pandas 2 it was \
             24 hours. {advice}"
        ),
        fix: is_one_day
            .then(|| replacement(checker, frequency.range(), "\"24h\"".to_string()))
            .flatten(),
    })
}

/// `ts.index + pd.offsets.Day(1)` or `ts.index - pd.offsets.Day(1)`.
fn day_offset<'a>(checker: &Checker<'a>, binary: &'a ExprBinOp) -> Option<Finding> {
    let sign = match binary.op {
        Operator::Add => '+',
        Operator::Sub => '-',
        _ => return None,
    };
    let Expr::Call(day) = binary.right.as_ref() else {
        return None;
    };
    if !matches!(
        qualified_in(checker, &day.func, "pandas")?.segments(),
        ["pandas", "offsets", "Day"] | ["pandas", "tseries", "offsets", "Day"]
    ) {
        return None;
    }
    let count = match (day.arguments.args.as_ref(), day.arguments.keywords.as_ref()) {
        ([count], []) if is_arithmetic(count, &is_repeatable_receiver) => Some(count),
        _ => None,
    };
    let (advice, fix) = match count {
        Some(count) => {
            let count = checker.slice(count);
            let moved = range_in_parent(checker, &binary.left, binary.into());
            (
                format!("{} {sign} pd.Timedelta(days={count})", checker.slice(moved)),
                timedelta(checker, day, count),
            )
        }
        None => ("pd.Timedelta(days=...)".to_string(), None),
    };
    Some(Finding {
        range: binary.range(),
        message: format!(
            "On pandas 3 the Day offset is a calendar day, so on datetimes with a time zone this \
             raises ValueError when a result falls in a daylight saving change. On pandas 2 it was \
             24 hours. Write {advice} to keep 24 hours."
        ),
        fix,
    })
}

fn timedelta(checker: &Checker<'_>, day: &ExprCall, count: &str) -> Option<Fix> {
    if has_comment(checker, day.range()) {
        return None;
    }
    let (timedelta, import) = isolated_module_member(checker, "pandas", "pd", "Timedelta")?;
    Some(
        Fix::unsafe_edits(
            Edit::range_replacement(format!("{timedelta}(days={count})"), day.range()),
            import.edit,
        )
        .isolate(import.isolation),
    )
}

/// `ts.resample("D", offset="6h")` or `pd.Grouper(freq="D", origin="start")`.
fn moved_bins<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> Vec<Finding> {
    let frequency = match call.func.as_ref() {
        Expr::Attribute(attr) if attr.attr.as_str() == "resample" => {
            call.arguments.find_argument_value("rule", 0)
        }
        // The first argument of a Grouper is its key.
        function if is_pandas_function(checker, function, "Grouper") => call
            .arguments
            .find_keyword("freq")
            .map(|frequency| &frequency.value),
        _ => None,
    };
    if frequency.and_then(day_count).is_none() {
        return Vec::new();
    }
    call.arguments
        .keywords
        .iter()
        .filter(|keyword| {
            matches!(keyword.arg.as_deref(), Some("offset" | "origin"))
                && !matches!(
                    &keyword.value,
                    Expr::StringLiteral(origin) if origin.value.to_str() == "start_day"
                )
        })
        .map(|keyword| Finding {
            range: keyword.range(),
            message: "On pandas 3 a day frequency ignores offset and origin when the index has a \
                      time zone, so the bins start at midnight. Write the frequency in hours, such \
                      as \"24h\" for \"D\". Those bins keep the offset and move by an hour at a \
                      daylight saving change."
                .to_string(),
            fix: None,
        })
        .collect()
}
