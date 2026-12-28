use ruff_python_ast::{Expr, ExprCall};
use ruff_source_file::LineRanges;
use ruff_text_size::{Ranged, TextRange, TextSize};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{append_argument, has_comment, is_pandas_function, lists_every_argument};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/mixed-offsets-without-utc",
    name: "mixed-offsets-without-utc",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass `utc=True` to `to_datetime` when the format reads a UTC offset.",
};

/// Check `pd.to_datetime(texts, format="%Y-%m-%d %H:%M%z")`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let arguments = &call.arguments;
    if !checker.is_rule_enabled(&RULE)
        || arguments.find_keyword("utc").is_some()
        || !arguments
            .find_keyword("format")
            .is_some_and(|format| reads_offset(checker, &format.value))
        || !is_pandas_function(checker, &call.func, "to_datetime")
    {
        return;
    }
    let can_fix = lists_every_argument(arguments)
        && !has_comment(checker, arguments.range())
        && !has_line_continuation(checker, arguments.range());
    let fix = can_fix
        .then(|| append_argument(checker, arguments, "utc=True"))
        .flatten();
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "This format reads a UTC offset, and on pandas 3 to_datetime raises ValueError when the \
         offsets differ, as local times do across a daylight saving change. Pass utc=True, then \
         convert with dt.tz_convert.",
        fix,
    );
}

fn reads_offset(checker: &Checker<'_>, format: &Expr) -> bool {
    matches!(format, Expr::StringLiteral(_) | Expr::FString(_))
        && checker.slice(format).contains("%z")
}

/// Returns `true` if a line that ends inside `range` ends in a backslash.
fn has_line_continuation(checker: &Checker<'_>, range: TextRange) -> bool {
    checker
        .indexer()
        .continuation_line_starts()
        .iter()
        .any(|start| {
            let backslash = checker.source().line_end(*start) - TextSize::from(1);
            range.contains(backslash)
        })
}
