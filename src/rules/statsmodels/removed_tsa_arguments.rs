use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "statsmodels/removed-tsa-arguments",
    name: "removed-tsa-arguments",
    pack: Pack::Statsmodels,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Statsmodels 0.15 removed old_names, verbose, and nlags=None from TSA calls.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    match name {
        "AutoReg" | "ar_select_order" => {
            let Some(kw) = call.arguments.find_keyword("old_names") else {
                return;
            };
            let message = "Statsmodels 0.15 removed old_names from AutoReg and ar_select_order. Drop the keyword and update any code that reads the old parameter labels.";
            report_removed_keyword(checker, call, kw, message);
        }
        "grangercausalitytests" => {
            let Some(kw) = call.arguments.find_keyword("verbose") else {
                return;
            };
            let message = "Statsmodels 0.15 removed verbose from grangercausalitytests. Drop the keyword and read the returned dictionary for test results.";
            report_removed_keyword(checker, call, kw, message);
        }
        "kpss" => check_kpss_nlags(checker, call),
        _ => {}
    }
}

fn report_removed_keyword(
    checker: &mut Checker<'_>,
    call: &ExprCall,
    kw: &ruff_python_ast::Keyword,
    message: &str,
) {
    let fix = remove_keyword_argument(&call.arguments, kw, checker.tokens(), checker.source())
        .map(Fix::unsafe_edit);
    checker.report_fact(
        &RULE,
        call.range(),
        message,
        fix,
        Evidence::note(kw.range(), "Removed keyword passed explicitly"),
    );
}

fn check_kpss_nlags(checker: &mut Checker<'_>, call: &ExprCall) {
    let none_expr = if let Some(kw) = call.arguments.find_keyword("nlags") {
        matches!(kw.value, Expr::NoneLiteral(_)).then_some(&kw.value)
    } else if !call.arguments.args.iter().any(Expr::is_starred_expr)
        && let Some(pos) = call.arguments.args.get(2)
    {
        matches!(pos, Expr::NoneLiteral(_)).then_some(pos)
    } else {
        None
    };

    let Some(expr) = none_expr else {
        return;
    };

    let message = "Statsmodels 0.15 rejects None for nlags in kpss. Use \"auto\" for the automatic lag selection previously used for None.";
    let fix = Fix::unsafe_edit(Edit::range_replacement(
        "\"auto\"".to_string(),
        expr.range(),
    ));
    checker.report_fact(
        &RULE,
        expr.range(),
        message,
        Some(fix),
        Evidence::note(expr.range(), "nlags is a literal None"),
    );
}
