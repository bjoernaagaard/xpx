use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "dspy/mipro-v2-invalid-auto",
    name: "mipro-v2-invalid-auto",
    pack: Pack::Dspy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Validate `auto=` string literals on `dspy.MIPROv2`.",
};

const MESSAGE: &str = "MIPROv2(auto=...) only accepts None, 'light', 'medium', or 'heavy' and raises ValueError for any other string.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(auto_kw) = call.arguments.find_keyword("auto") else {
        return;
    };
    let Expr::StringLiteral(str_lit) = &auto_kw.value else {
        return;
    };
    if matches!(str_lit.value.to_str(), "light" | "medium" | "heavy") {
        return;
    }

    if checker
        .indexer()
        .comment_ranges()
        .intersects(auto_kw.value.range())
    {
        checker.report(&RULE, call.range(), MESSAGE);
    } else {
        let edit = Edit::range_replacement("\"medium\"".to_string(), auto_kw.value.range());
        checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edit(edit));
    }
}
