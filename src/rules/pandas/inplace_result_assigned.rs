use ruff_diagnostics::Fix;
use ruff_python_ast::StmtAssign;
use ruff_python_ast::helpers::is_const_true;
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::method_call;

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/inplace-result-assigned",
    name: "inplace-result-assigned",
    pack: Pack::Pandas,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Drop `inplace=True` where the result is assigned, because the call returns None.",
};

/// Check the statement `df = df.dropna(inplace=True)`.
pub fn check<'a>(checker: &mut Checker<'a>, assign: &'a StmtAssign) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let (Some(target), Some((_, arguments))) = (assign.targets.last(), method_call(&assign.value))
    else {
        return;
    };
    let Some(inplace) = arguments
        .find_keyword("inplace")
        .filter(|inplace| is_const_true(&inplace.value))
    else {
        return;
    };
    let message = format!(
        "A call with inplace=True returns None, so {} is None after this line. Drop inplace=True \
         and keep the assignment.",
        checker.slice(target)
    );
    let fix = remove_keyword_argument(arguments, inplace, checker.tokens(), checker.source())
        .map(Fix::unsafe_edit);
    checker.report_full(
        &RULE,
        RULE.severity,
        TextRange::new(target.start(), assign.end()),
        message,
        fix,
    );
}
