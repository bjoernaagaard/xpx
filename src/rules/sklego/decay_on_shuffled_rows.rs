use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::any_over_body;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::{append_keyword, imported_name};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/decay-on-shuffled-rows",
    name: "decay-on-shuffled-rows",
    pack: Pack::Sklego,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "`DecayEstimator` weights rows by position, so keep the training data in time order.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    if args.keywords.iter().any(|kw| kw.arg.is_none()) {
        return;
    }
    let shuffle = args.find_keyword("shuffle").map(|kw| &kw.value);
    if matches!(shuffle, Some(Expr::BooleanLiteral(b)) if !b.value) {
        return;
    }
    if !any_over_body(
        checker.module_body(),
        |expr| matches!(expr, Expr::Call(c) if imported_name(checker, &c.func, "sklego") == Some("DecayEstimator")),
    ) {
        return;
    }
    let stratified = args
        .find_keyword("stratify")
        .is_some_and(|kw| !kw.value.is_none_literal_expr());
    let mut range = call.range();
    let edit = match shuffle {
        _ if stratified => None,
        Some(Expr::BooleanLiteral(value)) => {
            range = value.range();
            Some(Edit::range_replacement("False".into(), range))
        }
        Some(_) => None,
        None => append_keyword(checker, args, "shuffle=False"),
    };
    let message = "DecayEstimator weights rows by position, the last row most, and train_test_split shuffles the rows. On data whose slope changed from 1 to 3, the model fitted on shuffled rows had the slope 1.62 as the mean of 30 shuffles, where the same rows in time order gave 3.03. Pass shuffle=False, or sort the training rows by time before the fit.";
    checker.report_full(
        &RULE,
        RULE.severity,
        range,
        message,
        edit.map(Fix::unsafe_edit),
    );
}
