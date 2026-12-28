use super::{argument_range, numpy_attr};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/positional-tolerance",
    name: "positional-tolerance",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Safe,
    summary: "Name the third argument of isclose and allclose as rtol.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    let [a, b, tol] = &*args.args else { return };
    if tol.is_starred_expr()
        || args.find_keyword("atol").is_some()
        || args.keywords.first().is_some_and(|k| k.arg.is_none())
        || checker.slice(tol).to_ascii_lowercase().contains("rtol")
        || numpy_attr(checker, &call.func).is_none()
    {
        return;
    }
    let fix = if a.is_starred_expr() || b.is_starred_expr() || args.find_keyword("rtol").is_some() {
        None
    } else {
        let range = argument_range(checker, tol, args);
        let edit = if tol.is_named_expr() && range == tol.range() {
            Edit::range_replacement(format!("rtol=({})", checker.slice(tol)), range)
        } else {
            Edit::insertion("rtol=".to_owned(), range.start())
        };
        Some(Fix::safe_edit(edit))
    };
    checker.report_full(&RULE,RULE.severity,call.range(),"The third argument is a relative tolerance. Name it rtol, or use atol if you meant an absolute tolerance.",fix);
}
