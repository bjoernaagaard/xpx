use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::{append_keyword, set_keyword};
use crate::rules::coreforecast::is_nonpositive_int_literal;
use crate::rules::linearmodels::has_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "utilsforecast/future-exog-zero-horizon",
    name: "future-exog-zero-horizon",
    pack: Pack::Utilsforecast,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "future_exog_to_historic defaults to h=0; pass a positive horizon h.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if !checker.is_rule_enabled(&RULE) || has_unpacking(&call.arguments) {
        return;
    }

    let bad_horizon = match call.arguments.find_argument_value("h", 3) {
        None => true,
        Some(expr) => is_nonpositive_int_literal(expr),
    };
    if !bad_horizon {
        return;
    }

    let edit = if call.arguments.find_keyword("h").is_some() {
        set_keyword(checker, &call.arguments, "h", "1")
    } else if let Some(pos_h) = call.arguments.args.get(3) {
        (!checker.indexer().comment_ranges().intersects(pos_h.range()))
            .then(|| Edit::range_replacement("1".to_string(), pos_h.range()))
    } else {
        append_keyword(checker, &call.arguments, "h=1")
    };

    let message = "future_exog_to_historic defaults to h=0 and returns the frame unchanged with an empty future frame. Pass a positive forecast horizon h.";
    let fix = edit.map(Fix::unsafe_edit);
    checker.report_fact(
        &RULE,
        call.range(),
        message,
        fix,
        Evidence::note(call.func.range(), "Resolves to future_exog_to_historic"),
    );
}
