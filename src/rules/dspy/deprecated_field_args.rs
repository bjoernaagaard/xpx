use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_python_ast::helpers::side_effect;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "dspy/deprecated-field-args",
    name: "deprecated-field-args",
    pack: Pack::Dspy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Safe,
    summary: "Remove deprecated `prefix`, `format`, or `parser` kwargs on `InputField`/`OutputField`.",
};

const MESSAGE: &str = "prefix, format, and parser on InputField/OutputField are deprecated and ignored in DSPy. Remove them or use desc and type annotations instead.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(kw) = call
        .arguments
        .find_keyword("prefix")
        .or_else(|| call.arguments.find_keyword("format"))
        .or_else(|| call.arguments.find_keyword("parser"))
    else {
        return;
    };

    if side_effect(&kw.value, |id| checker.semantic().has_builtin_binding(id)).is_absent()
        && let Some(edit) =
            remove_keyword_argument(&call.arguments, kw, checker.tokens(), checker.source())
    {
        checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::safe_edit(edit));
    } else {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}
