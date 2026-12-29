use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/skfolio-shuffled-returns-split",
    name: "skfolio-shuffled-returns-split",
    pack: Pack::Skfolio,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid shuffled splits of asset returns.",
};

#[cfg(feature = "typed")]
use super::typed::{boolean, diagnostic, evidence, has_layout, keyword, member, origin, skfolio};
#[cfg(feature = "typed")]
use crate::checker::Checker;
#[cfg(feature = "typed")]
use ruff_diagnostics::Fix;
#[cfg(feature = "typed")]
use ruff_python_ast::{Expr, ExprCall};
#[cfg(feature = "typed")]
use ruff_text_size::Ranged;

#[cfg(feature = "typed")]
fn shuffled<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a ExprCall> {
    let cv = expr.as_call_expr()?;
    match member(checker, &cv.func, "sklearn")? {
        "ShuffleSplit" => Some(cv),
        "KFold" if boolean(cv, "shuffle") == Some(true) => Some(cv),
        _ => None,
    }
}

#[cfg(feature = "typed")]
pub fn check_split<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, splitter: &'a Expr) {
    let Some(cv) = shuffled(checker, splitter) else {
        return;
    };
    let Some(data) = call.arguments.find_positional(0) else {
        return;
    };
    check_folds(checker, call, data, cv);
}

#[cfg(feature = "typed")]
fn check_folds<'a>(
    checker: &mut Checker<'a>,
    call: &'a ExprCall,
    data: &'a Expr,
    cv: &'a ExprCall,
) {
    let Some(conversion) = origin(checker, data) else {
        return;
    };
    if skfolio(checker, &conversion.func) != Some("prices_to_returns") {
        return;
    }
    let mut report = diagnostic(
        checker,
        &RULE,
        call.range(),
        "Shuffled folds can train on future skfolio asset returns. All 4 shuffled KFold folds on 20 rows trained on observations after the first test row. Use WalkForward for forward evaluation.",
        &conversion.func,
    );
    report.evidence.push(evidence(checker, &cv.func));
    checker.emit(report);
}

#[cfg(feature = "typed")]
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, index: usize) {
    let args = &call.arguments;
    if index == 1 {
        if let Some(cv) = keyword(call, "cv").and_then(|cv| shuffled(checker, cv))
            && let Some(data) = args.find_argument_value("X", 1)
            && skfolio(checker, &call.func).is_some()
        {
            check_folds(checker, call, data, cv);
        }
        return;
    }
    let Some(data) = args.find_positional(0) else {
        return;
    };
    let Some(conversion) = origin(checker, data) else {
        return;
    };
    if skfolio(checker, &conversion.func) != Some("prices_to_returns")
        || member(checker, &call.func, "sklearn").is_none()
    {
        return;
    }
    let (range, edit) = match args.find_keyword("shuffle") {
        Some(shuffle) if boolean(call, "shuffle") == Some(true) => (
            shuffle.range(),
            super::set_option(checker, call, Some(&shuffle.value), "shuffle", "False"),
        ),
        None if args.keywords.iter().all(|kw| kw.arg.is_some()) => {
            let edit = if has_layout(checker, args.range()) {
                None
            } else {
                super::set_option(checker, call, None, "shuffle", "False")
            };
            (call.range(), edit)
        }
        _ => return,
    };
    let mut report = diagnostic(
        checker,
        &RULE,
        range,
        "Shuffling skfolio asset returns can train on future observations. In a 20-row split, training included row 19 and testing included row 0. Split in observation order.",
        &conversion.func,
    );
    report.evidence.push(evidence(checker, &call.func));
    if keyword(call, "stratify").is_none_or(Expr::is_none_literal_expr)
        && args.keywords.iter().all(|kw| kw.arg.is_some())
    {
        report.fix = edit.map(Fix::unsafe_edit);
    }
    checker.emit(report);
}
