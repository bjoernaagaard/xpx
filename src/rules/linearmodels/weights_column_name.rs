use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::keyword_value;
use crate::rules::linearmodels::{ALL_MODELS, Callee, expected_to_raise};

pub static RULE: RuleMeta = RuleMeta {
    id: "linearmodels/weights-column-name",
    name: "weights-column-name",
    pack: Pack::Linearmodels,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Give a linearmodels model the weights and not the name of their column.",
};

pub(super) fn check(checker: &mut Checker<'_>, call: &ExprCall, callee: Callee<'_>) {
    let (class, takes_data) = match callee {
        Callee::Function(class) => (class, false),
        Callee::Builder { class, method } => (class, method == "from_formula"),
        Callee::Fit(_) => return,
    };
    let Some(weights) = keyword_value(call, "weights") else {
        return;
    };
    if !weights.is_string_literal_expr()
        || !ALL_MODELS.contains(&class)
        || !checker.is_rule_enabled(&RULE)
        || expected_to_raise(checker)
    {
        return;
    }
    let name = checker.slice(weights);
    let data = takes_data
        .then(|| call.arguments.find_argument_value("data", 1))
        .flatten()
        .and_then(Expr::as_name_expr);
    let (advice, fix) = match data {
        Some(data) => {
            let column = format!("{}[{name}]", checker.slice(data));
            let advice = format!("Write weights={column}, the column itself.");
            let fix = Fix::unsafe_edit(Edit::range_replacement(column, weights.range()));
            (advice, Some(fix))
        }
        None => (
            format!("Pass the column itself, such as data[{name}]."),
            None,
        ),
    };
    let message = format!(
        "weights takes the values, not the name of a column, and {name} raises TypeError on linearmodels 7.1 and AttributeError on 7.0. {advice}"
    );
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}
