use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_python_ast::helpers::is_const_true;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/indicator-normalize-ignored",
    name: "indicator-normalize-ignored",
    pack: Pack::Pymoo,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass zero_to_one to a distance indicator, which does not read normalize.",
};

/// Check a call that builds a distance indicator.
pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(keyword) = call.arguments.find_keyword("normalize") else {
        return;
    };
    let Some(name) = &keyword.arg else {
        return;
    };
    if !is_const_true(&keyword.value) || call.arguments.find_keyword("zero_to_one").is_some() {
        return;
    }
    let message = format!(
        "normalize is not read by {}, so the distances stay on the scale of the objectives. With a \
         front whose first objective runs to 1000, IGD with normalize=True gave 25.25, the same as \
         without it, where zero_to_one=True gave 0.082. Write zero_to_one=True.",
        checker.slice(&*call.func)
    );
    let fix = Fix::unsafe_edit(Edit::range_replacement(
        "zero_to_one".to_owned(),
        name.range(),
    ));
    checker.report_with_fix(&RULE, name.range(), message, fix);
}
