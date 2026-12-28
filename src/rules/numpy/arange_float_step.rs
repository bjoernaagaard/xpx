use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number, UnaryOp};
use ruff_text_size::Ranged;

use super::{has_comment, numpy_attr};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/arange-float-step",
    name: "arange-float-step",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use linspace for a grid with an inexact step.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    let [start, stop, ..] = args.args.as_ref() else {
        return;
    };
    let Some(step) = args.find_argument_value("step", 2) else {
        return;
    };
    if !inexact(checker, step)
        || (args.len() != 3
            && (args.args.len() < 2
                || args.args.len() > 3
                || args.keywords.iter().any(|kw| kw.arg.is_none())))
    {
        return;
    }
    let Some(attr) = numpy_attr(checker, &call.func) else {
        return;
    };
    let fix = if args.len() == 3
        && !start.is_starred_expr()
        && !stop.is_starred_expr()
        && !has_comment(checker, call)
    {
        let np = checker.slice(&*attr.value);
        let text = format!(
            "{np}.linspace({}, {}, int(round(({} - {}) / {})), endpoint=False)",
            checker.slice(start),
            checker.slice(stop),
            operand(checker, stop),
            operand(checker, start),
            checker.slice(step)
        );
        Some(Fix::unsafe_edit(Edit::range_replacement(
            text,
            call.range(),
        )))
    } else {
        None
    };
    checker.report_full(
        &RULE, RULE.severity, call.range(),
        "Rounding can change the length of arange or include the stop value. Use linspace with an explicit count and endpoint=False.",
        fix,
    );
}

fn operand(checker: &Checker<'_>, expr: &Expr) -> String {
    let text = checker.slice(expr);
    if matches!(
        expr,
        Expr::Name(_) | Expr::NumberLiteral(_) | Expr::Attribute(_) | Expr::Call(_)
    ) {
        text.to_owned()
    } else {
        format!("({text})")
    }
}

fn inexact(checker: &Checker<'_>, mut expr: &Expr) -> bool {
    while let Expr::UnaryOp(unary) = expr
        && matches!(unary.op, UnaryOp::UAdd | UnaryOp::USub)
    {
        expr = &unary.operand;
    }
    let Expr::NumberLiteral(n) = expr else {
        return false;
    };
    let Number::Float(value) = n.value else {
        return false;
    };
    let raw = checker.slice(expr);
    let cleaned = raw.replace('_', "");
    if cleaned.contains("e-") || cleaned.contains("E-") {
        return (value * 64.0).fract() != 0.0;
    }
    if cleaned.contains(['e', 'E']) {
        return false;
    }
    // Multiples of 1/64 have at most six fractional digits. Check the
    // literal too, so rounding a longer decimal cannot hide an inexact step.
    cleaned.split_once('.').is_some_and(|(_, fraction)| {
        fraction.trim_end_matches('0').len() > 6 || (value * 64.0).fract() != 0.0
    })
}
