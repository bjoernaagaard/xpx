use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number, UnaryOp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "optuna_integration/optuna-search-cv-nonpositive-max-iter",
    name: "optuna-search-cv-nonpositive-max-iter",
    pack: Pack::OptunaIntegration,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Reject zero or negative max_iter on OptunaSearchCV calls.",
};

const MESSAGE: &str = "OptunaSearchCV requires max_iter > 0 and raises ValueError for zero or negative max_iter. Pass a positive integer.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(kw) = call.arguments.find_keyword("max_iter") else {
        return;
    };
    let is_nonpositive = match &kw.value {
        Expr::NumberLiteral(num) => {
            matches!(&num.value, Number::Int(i) if i.as_i64() == Some(0))
        }
        Expr::UnaryOp(unary) => unary.op == UnaryOp::USub,
        _ => false,
    };
    if !is_nonpositive {
        return;
    }

    let edit = Edit::range_replacement("100".to_string(), kw.value.range());
    checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edit(edit));
}
