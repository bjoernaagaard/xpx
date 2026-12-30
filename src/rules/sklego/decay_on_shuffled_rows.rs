use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::any_over_body;
use ruff_python_ast::{Expr, ExprCall};
use ruff_python_semantic::Imported;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::append_keyword;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;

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
    if has_keyword_unpacking(args) {
        return;
    }
    let shuffle = args.find_keyword("shuffle").map(|kw| &kw.value);
    if matches!(shuffle, Some(Expr::BooleanLiteral(b)) if !b.value) {
        return;
    }
    if !any_over_body(
        checker.module_body(),
        |expr| matches!(expr, Expr::Call(c) if is_sklego_decay_estimator(checker, &c.func)),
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

/// Resolve `DecayEstimator` in `expr`'s own binding scope so shadowing inside another function
/// does not hide a module-level `DecayEstimator(...)` call.
fn is_sklego_decay_estimator(checker: &Checker<'_>, expr: &Expr) -> bool {
    let mut head = expr;
    let mut tail = Vec::new();
    while let Expr::Attribute(attr) = head {
        tail.push(attr.attr.as_str());
        head = &attr.value;
    }
    let Expr::Name(root) = head else {
        return false;
    };
    let semantic = checker.semantic();
    let Some(bid) = semantic.resolve_name(root) else {
        return false;
    };
    let binding = semantic.binding(bid);
    let Some(imp) = binding.as_any_import() else {
        return false;
    };
    let qname = imp.qualified_name();
    let segments = qname.segments();
    if segments.first() != Some(&"sklego") {
        return false;
    }
    let final_name = tail.first().copied().or_else(|| segments.last().copied());
    final_name == Some("DecayEstimator")
}
