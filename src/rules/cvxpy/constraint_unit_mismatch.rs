use ruff_python_ast::{CmpOp, Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::cvxpy::{is_cvxpy_symbol, unique_local_rhs};

pub static RULE: RuleMeta = RuleMeta {
    id: "cvxpy/constraint-unit-mismatch",
    name: "constraint-unit-mismatch",
    pack: Pack::Cvxpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Convert both sides of a CVXPY constraint to matching units before comparing.",
};

const MESSAGE: &str =
    "Convert both sides of the CVXPY constraint to the same units before comparing them.";

const KNOWN_UNIT_TAGS: &[&str] = &[
    // Currencies
    "usd",
    "eur",
    "gbp",
    "jpy",
    "chf",
    "cad",
    "aud",
    "cny",
    "rmb",
    "sek",
    "nok",
    "dkk",
    "hkd",
    "sgd",
    "inr",
    "brl",
    "krw",
    "mxn",
    "zar",
    // Ratios / proportions
    "fraction",
    "percent",
    "%",
    "bps",
    "bp",
    "ratio",
    "decimal",
    // Time / frequency
    "s",
    "sec",
    "ms",
    "min",
    "h",
    "hr",
    "hour",
    "d",
    "day",
    "week",
    "month",
    "yr",
    "year",
    "daily",
    "monthly",
    "annual",
    "annualized",
    // Physical / energy / mass / length
    "w",
    "kw",
    "mw",
    "gw",
    "wh",
    "kwh",
    "mwh",
    "gwh",
    "j",
    "kj",
    "mj",
    "g",
    "kg",
    "t",
    "ton",
    "lb",
    "m",
    "km",
    "cm",
    "mm",
    "ft",
    "mi",
    "l",
    "ml",
    "gal",
];

pub fn check_problem_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(constraints_expr) = call.arguments.find_argument_value("constraints", 1) else {
        return;
    };
    let resolved = match constraints_expr {
        Expr::Name(_) => unique_local_rhs(checker, constraints_expr).unwrap_or(constraints_expr),
        other => other,
    };
    let elts: &[Expr] = match resolved {
        Expr::List(list) => &list.elts,
        Expr::Tuple(tuple) => &tuple.elts,
        _ => return,
    };

    for constraint in elts {
        let Expr::Compare(cmp) = constraint else {
            continue;
        };
        let [op] = cmp.ops.as_ref() else {
            continue;
        };
        let [left, right] = cmp.operands.as_ref() else {
            continue;
        };
        if !matches!(
            op,
            CmpOp::Eq | CmpOp::Lt | CmpOp::LtE | CmpOp::Gt | CmpOp::GtE
        ) {
            continue;
        }
        let Some(left_unit) = leaf_unit_tag(checker, left) else {
            continue;
        };
        let Some(right_unit) = leaf_unit_tag(checker, right) else {
            continue;
        };
        if !left_unit.eq_ignore_ascii_case(right_unit) {
            checker.report(&RULE, cmp.range(), MESSAGE);
        }
    }
}

fn leaf_unit_tag<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a str> {
    let resolved = match expr {
        Expr::Name(_) => unique_local_rhs(checker, expr)?,
        Expr::Call(_) => expr,
        _ => return None,
    };
    let Expr::Call(call) = resolved else {
        return None;
    };
    if !is_cvxpy_symbol(checker, &call.func, "Variable")
        && !is_cvxpy_symbol(checker, &call.func, "Parameter")
    {
        return None;
    }
    let name_expr = call.arguments.find_argument_value("name", 1)?;
    let Expr::StringLiteral(name_lit) = name_expr else {
        return None;
    };
    extract_known_unit_tag(name_lit.value.to_str())
}

fn extract_known_unit_tag(name: &str) -> Option<&str> {
    let trimmed = name.trim();
    let without_close = trimmed.strip_suffix(']')?;
    let open = without_close.rfind('[')?;
    let tag = without_close[open + 1..].trim();
    if tag.is_empty() {
        return None;
    }
    KNOWN_UNIT_TAGS
        .iter()
        .copied()
        .find(|known| known.eq_ignore_ascii_case(tag))
}
