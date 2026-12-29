use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/skfolio-weight-drift-uncompounded",
    name: "skfolio-weight-drift-uncompounded",
    pack: Pack::Skfolio,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Check compounding for portfolios with drifting weights.",
};

#[cfg(feature = "typed")]
use super::typed::{boolean, diagnostic, evidence, has_layout, skfolio};
#[cfg(feature = "typed")]
use crate::checker::Checker;
#[cfg(feature = "typed")]
use ruff_diagnostics::Fix;
#[cfg(feature = "typed")]
use ruff_python_ast::{ArgOrKeyword, Expr, ExprCall};
#[cfg(feature = "typed")]
use ruff_text_size::Ranged;

#[cfg(feature = "typed")]
pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let args = &call.arguments;
    if args.iter_source_order().any(ArgOrKeyword::is_variadic) {
        return;
    }
    let child = if name == "Portfolio" {
        if boolean(call, "weight_drift") != Some(true) {
            return;
        }
        None
    } else {
        let Some(Expr::List(list)) = args.find_argument_value("portfolios", 0) else {
            return;
        };
        let Some(portfolio) = list.elts.iter().filter_map(Expr::as_call_expr).find(|c| {
            boolean(c, "weight_drift") == Some(true)
                && skfolio(checker, &c.func) == Some("Portfolio")
        }) else {
            return;
        };
        Some(portfolio)
    };
    let position = if child.is_some() { 6 } else { 10 };
    let (range, edit) = match args.find_keyword("compounded") {
        Some(option) if boolean(call, "compounded") == Some(false) => (
            option.range(),
            super::set_option(checker, call, Some(&option.value), "compounded", "True"),
        ),
        None if args.find_positional(position).is_none() => {
            let edit = if has_layout(checker, args.range()) {
                None
            } else {
                super::set_option(checker, call, None, "compounded", "True")
            };
            (call.range(), edit)
        }
        _ => return,
    };
    if skfolio(checker, &call.func).is_none() {
        return;
    }
    let mut report = diagnostic(
        checker,
        &RULE,
        range,
        "skfolio weight drift changes period returns. Set compounded=True if you want accumulated wealth. Two drifted periods ended at 1.22 with compounding.",
        &call.func,
    );
    if let Some(portfolio) = child {
        report.evidence.push(evidence(checker, &portfolio.func));
    }
    report.fix = edit.map(Fix::unsafe_edit);
    checker.emit(report);
}
