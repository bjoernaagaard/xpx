use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skore/evaluate-invalid-string-splitter",
    name: "evaluate-invalid-string-splitter",
    pack: Pack::Skore,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Reject string literals other than `'prefit'` for `splitter=` in `skore.evaluate()`.",
};

const MESSAGE: &str = "skore.evaluate() only accepts 'prefit' as a string splitter and raises ValueError for any other string. Pass 'prefit', an integer fold count, a float test size, or a scikit-learn splitter object.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(kw) = call.arguments.find_keyword("splitter") else {
        return;
    };
    let Expr::StringLiteral(str_lit) = &kw.value else {
        return;
    };
    if str_lit.value.to_str() == "prefit" {
        return;
    }

    let edit = Edit::range_replacement("\"prefit\"".to_string(), kw.value.range());
    checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edit(edit));
}
