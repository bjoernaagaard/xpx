use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{append_argument, has_comment, has_line_continuation, lists_every_argument};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/to-csv-append-header",
    name: "to-csv-append-header",
    pack: Pack::Pandas,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass `header=` to `to_csv(mode=\"a\")`, which writes the header on every call.",
};

/// Check `part.to_csv(path, mode="a")`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let arguments = &call.arguments;
    let appends = arguments.find_keyword("mode").is_some_and(|mode| {
        matches!(&mode.value, Expr::StringLiteral(mode) if matches!(mode.value.to_str(), "a" | "a+"))
    });
    if !appends || arguments.find_argument("header", 5).is_some() {
        return;
    }
    let can_fix = lists_every_argument(arguments)
        && !has_comment(checker, arguments.range())
        && !has_line_continuation(checker, arguments.range());
    let fix = can_fix
        .then(|| append_argument(checker, arguments, "header=False"))
        .flatten();
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "to_csv with mode=\"a\" writes the header again on every call, so the file holds header \
         rows among the data. Pass header=False, or header=not os.path.exists(path) for the first \
         write.",
        fix,
    );
}
