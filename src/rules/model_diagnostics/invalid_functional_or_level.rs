use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number, UnaryOp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "model_diagnostics/invalid-functional-or-level",
    name: "invalid-functional-or-level",
    pack: Pack::ModelDiagnostics,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Validate `functional=` and `level=` literals passed to `model_diagnostics`.",
};

const FUNCTIONAL_MESSAGE: &str = "functional must be one of \"mean\", \"median\", \"expectile\", or \"quantile\" in model_diagnostics; any other literal raises ValueError.";
const LEVEL_MESSAGE: &str = "level in model_diagnostics must strictly satisfy 0 < level < 1 (for example 0.5 or 0.9, not 0, 1, or percentages like 90); values outside (0, 1) raise ValueError.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, func_name: &str) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    if supports_functional(func_name)
        && let Some(kw) = call.arguments.find_keyword("functional")
        && let Expr::StringLiteral(str_lit) = &kw.value
        && !matches!(
            str_lit.value.to_str(),
            "mean" | "median" | "expectile" | "quantile"
        )
    {
        let edit = Edit::range_replacement("\"mean\"".to_string(), kw.value.range());
        checker.report_with_fix(
            &RULE,
            call.range(),
            FUNCTIONAL_MESSAGE,
            Fix::unsafe_edit(edit),
        );
    }

    if let Some(kw) = call.arguments.find_keyword("level")
        && is_out_of_range_level(checker, &kw.value)
    {
        let edit = Edit::range_replacement("0.5".to_string(), kw.value.range());
        checker.report_with_fix(&RULE, call.range(), LEVEL_MESSAGE, Fix::unsafe_edit(edit));
    }
}

fn supports_functional(func_name: &str) -> bool {
    matches!(
        func_name,
        "decompose"
            | "plot_murphy_diagram"
            | "ElementaryScore"
            | "compute_bias"
            | "plot_bias"
            | "plot_reliability_diagram"
            | "identification_function"
    )
}

fn is_out_of_range_level(checker: &Checker<'_>, expr: &Expr) -> bool {
    match expr {
        Expr::UnaryOp(unary) if unary.op == UnaryOp::USub => {
            matches!(
                unary.operand.as_ref(),
                Expr::NumberLiteral(num) if matches!(num.value, Number::Int(_) | Number::Float(_))
            )
        }
        Expr::UnaryOp(unary) if unary.op == UnaryOp::UAdd => {
            is_unsigned_out_of_range_level(checker, &unary.operand)
        }
        other => is_unsigned_out_of_range_level(checker, other),
    }
}

fn is_unsigned_out_of_range_level(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::NumberLiteral(num) = expr else {
        return false;
    };
    match &num.value {
        Number::Int(_) => true,
        Number::Float(_) => is_out_of_range_float_text(checker.slice(expr)),
        Number::Complex { .. } => false,
    }
}

fn is_out_of_range_float_text(raw: &str) -> bool {
    let (mantissa, exp_opt) = match raw.find(['e', 'E']) {
        Some(idx) => (&raw[..idx], Some(&raw[idx + 1..])),
        None => (raw, None),
    };
    let (int_part, frac_opt) = match mantissa.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (mantissa, None),
    };

    let int_is_zero = is_zeros_or_underscores(int_part);
    let frac_is_zero = frac_opt.is_none_or(is_zeros_or_underscores);

    // Zero-valued float (0., .0, 0e2, 0.0e-5).
    if int_is_zero && frac_is_zero {
        return true;
    }

    // Nonzero integer part with no negative nonzero exponent (1.0, 1_0.0, 1e2, 1e-0).
    if !int_is_zero {
        let has_negative_nonzero_exp = exp_opt.is_some_and(|exp| {
            exp.strip_prefix('-')
                .is_some_and(|rest| !is_zeros_or_underscores(rest))
        });
        return !has_negative_nonzero_exp;
    }

    // Positive-exponent decimal with nonzero tenths digit (0.5e1, .1e1, 0.5e+2).
    if let Some(frac) = frac_opt
        && frac
            .as_bytes()
            .first()
            .is_some_and(|b| matches!(b, b'1'..=b'9'))
        && let Some(exp) = exp_opt
        && !exp.starts_with('-')
    {
        let exp_digits = exp.strip_prefix('+').unwrap_or(exp);
        if !is_zeros_or_underscores(exp_digits) {
            return true;
        }
    }

    false
}

fn is_zeros_or_underscores(s: &str) -> bool {
    s.bytes().all(|b| b == b'0' || b == b'_')
}
