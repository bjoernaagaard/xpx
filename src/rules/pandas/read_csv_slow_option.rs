use ruff_diagnostics::Fix;
use ruff_python_ast::helpers::is_const_false;
use ruff_python_ast::{Arguments, Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::is_pandas_function;

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/read-csv-slow-option",
    name: "read-csv-slow-option",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Drop an option that turns off the fast reader of `read_csv`.",
};

/// Check `engine="python"`, `low_memory=False` and `sep=None`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let arguments = &call.arguments;
    if !checker.is_rule_enabled(&RULE) || arguments.keywords.is_empty() {
        return;
    }
    let is_read_csv = is_pandas_function(checker, &call.func, "read_csv");
    if !is_read_csv && !is_pandas_function(checker, &call.func, "read_table") {
        return;
    }
    if is_read_csv
        && ["sep", "delimiter"].iter().any(|name| {
            arguments
                .find_keyword(name)
                .is_some_and(|separator| separator.value.is_none_literal_expr())
        })
    {
        checker.report(
            &RULE,
            call.range(),
            "sep=None makes read_csv guess the separator with the Python engine, which reads one \
             row at a time. Name the separator.",
        );
    }
    if let Some(engine) = arguments.find_keyword("engine")
        && matches!(&engine.value, Expr::StringLiteral(name) if name.value.to_str() == "python")
        && !needs_python_engine(arguments)
    {
        let fix = remove_keyword_argument(arguments, engine, checker.tokens(), checker.source())
            .map(Fix::unsafe_edit);
        checker.report_full(
            &RULE,
            RULE.severity,
            engine.range(),
            "engine=\"python\" reads the file on one thread and in Python. Drop it unless an \
             option needs it.",
            fix,
        );
    }
    if let Some(low_memory) = arguments.find_keyword("low_memory")
        && is_const_false(&low_memory.value)
    {
        checker.report(
            &RULE,
            low_memory.range(),
            "low_memory=False reads the whole file before it infers types, which turns off reading \
             on several threads. Pass dtype= for the columns that need it instead.",
        );
    }
}

/// Returns `true` for a call with `skipfooter` or a separator of several characters, which only the
/// Python engine takes. The C engine reads `\s+` too.
///
/// The spec counts the characters in the source, where `"\t"` has two. This counts the characters
/// of the value, because the C engine splits on a tab.
fn needs_python_engine(arguments: &Arguments) -> bool {
    arguments.find_keyword("skipfooter").is_some()
        || ["sep", "delimiter"].iter().any(|name| {
            arguments.find_keyword(name).is_some_and(|separator| {
                matches!(
                    &separator.value,
                    Expr::StringLiteral(text)
                        if text.value.chars().count() > 1 && text.value.to_str() != r"\s+"
                )
            })
        })
}
