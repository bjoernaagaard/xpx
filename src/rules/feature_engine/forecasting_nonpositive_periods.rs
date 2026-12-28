use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, ExprList, Number, UnaryOp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "feature_engine/forecasting-nonpositive-periods",
    name: "forecasting-nonpositive-periods",
    pack: Pack::FeatureEngine,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Disallow zero or negative `periods=` in `LagFeatures` and `WindowFeatures`.",
};

const MESSAGE: &str = "LagFeatures and WindowFeatures require periods >= 1 to prevent contemporaneous leakage and raise ValueError for zero or negative periods. Pass a positive integer (or list of positive integers for LagFeatures).";

#[derive(Clone, Copy, PartialEq, Eq)]
enum IntLiteralSign {
    Positive,
    NonPositive,
}

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, callee: &str) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(kw) = call.arguments.find_keyword("periods") else {
        return;
    };

    if classify_int_literal(&kw.value) == Some(IntLiteralSign::NonPositive) {
        let fix = Fix::unsafe_edit(Edit::range_replacement("1".to_string(), kw.value.range()));
        checker.report_with_fix(&RULE, call.range(), MESSAGE, fix);
        return;
    }

    if let Expr::List(list) = &kw.value {
        check_periods_list(checker, list, callee);
    }
}

fn check_periods_list<'a>(checker: &mut Checker<'a>, list: &'a ExprList, callee: &str) {
    let mut has_nonpositive = false;
    let mut all_int_literals = true;
    let mut kept_positive: Vec<&str> = Vec::new();

    for elt in &list.elts {
        match classify_int_literal(elt) {
            Some(IntLiteralSign::NonPositive) => has_nonpositive = true,
            Some(IntLiteralSign::Positive) => kept_positive.push(checker.slice(elt)),
            None => all_int_literals = false,
        }
    }

    if !has_nonpositive {
        return;
    }

    let fixable = callee == "LagFeatures"
        && all_int_literals
        && !kept_positive.is_empty()
        && !checker.indexer().comment_ranges().intersects(list.range());

    if fixable {
        let replacement = format!("[{}]", kept_positive.join(", "));
        let fix = Fix::unsafe_edit(Edit::range_replacement(replacement, list.range()));
        checker.report_with_fix(&RULE, list.range(), MESSAGE, fix);
    } else {
        checker.report(&RULE, list.range(), MESSAGE);
    }
}

fn classify_int_literal(expr: &Expr) -> Option<IntLiteralSign> {
    match expr {
        Expr::NumberLiteral(num) => match &num.value {
            Number::Int(int) => Some(if int.as_u8() == Some(0) {
                IntLiteralSign::NonPositive
            } else {
                IntLiteralSign::Positive
            }),
            _ => None,
        },
        Expr::UnaryOp(unary) => match unary.op {
            UnaryOp::USub => match unary.operand.as_ref() {
                Expr::NumberLiteral(num) if matches!(num.value, Number::Int(_)) => {
                    Some(IntLiteralSign::NonPositive)
                }
                _ => None,
            },
            UnaryOp::UAdd => match unary.operand.as_ref() {
                Expr::NumberLiteral(num) => match &num.value {
                    Number::Int(int) => Some(if int.as_u8() == Some(0) {
                        IntLiteralSign::NonPositive
                    } else {
                        IntLiteralSign::Positive
                    }),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}
