use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprBinOp, ExprCall, Number, Operator};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/mutation-prob-per-individual",
    name: "mutation-prob-per-individual",
    pack: Pack::Pymoo,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass the chance per variable to a mutation as prob_var, not as prob.",
};

/// Check a call that builds a mutation with the parameters `prob` and `prob_var`.
pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(keyword) = call.arguments.find_keyword("prob") else {
        return;
    };
    let Some(name) = &keyword.arg else {
        return;
    };
    if call.arguments.find_keyword("prob_var").is_some() || !is_rate_per_variable(&keyword.value) {
        return;
    }
    let value = checker.slice(&keyword.value);
    let message = format!(
        "prob is the share of individuals that mutate since pymoo 0.6.0, and prob_var is the \
         chance per variable. With prob=1/30 on 30 variables 2 percent of the individuals changed, \
         where prob_var=1/30 changed 57 percent, as prob=1/30 did on pymoo 0.5.0. Write \
         prob_var={value} if {value} is the chance per variable."
    );
    let fix = Fix::unsafe_edit(Edit::range_replacement("prob_var".to_owned(), name.range()));
    checker.report_with_fix(&RULE, name.range(), message, fix);
}

/// Returns `true` for 1 divided by something, and for a decimal number of at most 0.2.
fn is_rate_per_variable(value: &Expr) -> bool {
    match value {
        Expr::NumberLiteral(number) => {
            matches!(number.value, Number::Float(rate) if rate <= 0.2)
        }
        Expr::BinOp(operation) => starts_with_one_divided(operation),
        _ => false,
    }
}

/// Match `1 / n`, and longer terms that start with it, such as `1 / n * 2`.
fn starts_with_one_divided(operation: &ExprBinOp) -> bool {
    match &*operation.left {
        Expr::BinOp(left) => starts_with_one_divided(left),
        Expr::NumberLiteral(number) => {
            matches!(operation.op, Operator::Div | Operator::FloorDiv)
                && match &number.value {
                    Number::Int(value) => *value == 1,
                    Number::Float(value) => value.to_bits() == 1.0_f64.to_bits(),
                    Number::Complex { .. } => false,
                }
        }
        _ => false,
    }
}
