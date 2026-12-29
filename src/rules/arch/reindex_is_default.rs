use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::{has_keyword_unpacking, is_arch_model_or_result};

pub static RULE: RuleMeta = RuleMeta {
    id: "arch/reindex-is-default",
    name: "reindex-is-default",
    pack: Pack::Arch,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Drop redundant `reindex=False` on `arch` `forecast()` calls.",
};

const MESSAGE: &str = "reindex=False is the default of forecast since arch 6.2, so this argument does nothing. Drop it.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, receiver: &'a Expr) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(kw) = call.arguments.find_keyword("reindex") else {
        return;
    };
    if !matches!(kw.value, Expr::BooleanLiteral(ref lit) if !lit.value) {
        return;
    }
    if !is_arch_model_or_result(checker, receiver) {
        return;
    }

    if let Some(edit) =
        remove_keyword_argument(&call.arguments, kw, checker.tokens(), checker.source())
    {
        let fix = if has_keyword_unpacking(&call.arguments) {
            Fix::unsafe_edit(edit)
        } else {
            Fix::safe_edit(edit)
        };
        checker.report_with_fix(
            RULE.since("6.2").replacement(&[6, 2]),
            kw.range(),
            MESSAGE,
            fix,
        );
    } else {
        checker.report(&RULE, kw.range(), MESSAGE);
    }
}
