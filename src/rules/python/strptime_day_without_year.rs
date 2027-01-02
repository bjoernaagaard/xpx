use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::in_raises_context;

use super::{strptime_directives, strptime_format_literal};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/strptime-day-without-year",
    name: "strptime-day-without-year",
    pack: Pack::Python,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Include a year directive when parsing a day of month with strptime.",
};

const DAY_D_MESSAGE: &str = "This format has a day of month but no year, so Python 3.15 raises \
    ValueError. Earlier versions assume 1900, which has no 29 February. Add a year to both the \
    text and the format, using a leap year such as 2000 if the year does not matter.";

const DAY_D_FLAGGED_MESSAGE: &str = "Python 3.15 rejects the unsupported flag or width first; \
    after removing it, this format still has a day of month without a year and raises \
    ValueError on Python 3.15. Earlier versions assume 1900, which has no 29 February. Add a \
    year to both the text and the format, using a leap year such as 2000 if the year does not \
    matter.";

const DAY_E_MESSAGE: &str = "Python 3.15 deprecates %e without a year and 3.17 rejects it. \
    Add a year to both the text and the format.";

const DAY_E_FLAGGED_MESSAGE: &str = "Python 3.15 rejects the unsupported flag or width first; \
    after removing it, Python 3.15 deprecates %e without a year and 3.17 rejects it. Add a \
    year to both the text and the format.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(fmt_lit) = strptime_format_literal(checker, call) else {
        return;
    };
    if in_raises_context(checker) {
        return;
    }

    let mut has_day_d = false;
    let mut has_day_e = false;
    let mut has_flag_or_width = false;
    for directive in strptime_directives(fmt_lit.value.to_str()) {
        if directive.flags.contains('^') {
            return;
        }
        has_flag_or_width |= !directive.flags.is_empty();
        match directive.body {
            "Y" | "y" | "G" => return,
            "d" => has_day_d = true,
            "e" => has_day_e = true,
            _ => {}
        }
    }

    if has_day_d {
        let message = if has_flag_or_width {
            DAY_D_FLAGGED_MESSAGE
        } else {
            DAY_D_MESSAGE
        };
        checker.report(&RULE, fmt_lit.range(), message);
    } else if has_day_e {
        let message = if has_flag_or_width {
            DAY_E_FLAGGED_MESSAGE
        } else {
            DAY_E_MESSAGE
        };
        checker.report_full(&RULE, Severity::Warning, fmt_lit.range(), message, None);
    }
}
