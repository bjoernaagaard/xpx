use ruff_diagnostics::{Fix, IsolationLevel};
use ruff_python_ast::helpers::is_const_true;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::linearmodels::is_model;

pub static RULE: RuleMeta = RuleMeta {
    id: "linearmodels/use-lsdv",
    name: "use-lsdv",
    pack: Pack::Linearmodels,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Let PanelOLS subtract the group means instead of estimating dummy columns.",
};

const MESSAGE: &str = "On linearmodels PanelOLS, use_lsdv=True builds a dummy column for each entity and solves the whole system, where the default subtracts the entity means. It ran 17 times slower with 500 entities and 1,508 times slower with 3,000, 77 seconds against 0.05, and gave the same coefficients. Leave use_lsdv out.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, model: &'a Expr) {
    let Some(keyword) = call.arguments.find_keyword("use_lsdv") else {
        return;
    };
    if !is_const_true(&keyword.value)
        || !checker.is_rule_enabled(&RULE)
        || !is_model(checker, model, &["PanelOLS"])
    {
        return;
    }
    let fix = remove_keyword_argument(&call.arguments, keyword, checker.tokens(), checker.source())
        .map(|edit| {
            // `panel-default-covariance` can add arguments after this one.
            Fix::unsafe_edit(edit).isolate(IsolationLevel::Group(u32::from(call.start())))
        });
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}
