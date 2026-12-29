use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-categorical-vs-enum",
    name: "polars-categorical-vs-enum",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Suggest Enum for a Series with a fixed set of string labels.",
};

const MESSAGE: &str = "Categorical accepts every string label. Use Enum when you have a fixed list and want unknown labels to raise.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if let Some(dtype) = call.arguments.find_keyword("dtype")
        && super::is_polars(checker, &dtype.value, "Categorical")
    {
        checker.report_fact(
            &RULE,
            call.range(),
            MESSAGE,
            None,
            Evidence::note(dtype.value.range(), "Resolves to polars.Categorical"),
        );
    }
}
