use super::{minus_one, numpy_attr, one_arg, same, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall, Operator, helpers::any_over_expr};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/vecdot",
    name: "vecdot",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use numpy.vecdot for last-axis sums of products.",
};

pub fn check(checker: &mut Checker<'_>, c: &ExprCall) {
    let args = &c.arguments;
    if args.len() != 2
        || !args
            .find_argument_value("axis", 1)
            .is_some_and(|axis| minus_one(checker, axis))
    {
        return;
    }
    let Some(sum) = numpy_attr(checker, &c.func) else {
        return;
    };
    let Some(input) = args.find_positional(0) else {
        return;
    };
    let np = &*sum.value;
    let (a, b) = if let Expr::BinOp(op) = input
        && op.op == Operator::Mult
    {
        let left = conjugated(checker, &op.left, np).unwrap_or(&op.left);
        if !vector(left) || !vector(&op.right) {
            return;
        }
        (left, &*op.right)
    } else {
        if args.find_keyword("axis").is_none() {
            return;
        }
        let Some(value) = squared(checker, input, np) else {
            return;
        };
        if any_over_expr(value, Expr::is_call_expr) {
            return;
        }
        (value, value)
    };
    let fix = if any_over_expr(a, |e| {
        matches!(
            e,
            Expr::Generator(_) | Expr::Yield(_) | Expr::YieldFrom(_) | Expr::Named(_)
        )
    }) {
        None
    } else {
        unsafe_replacement(
            checker,
            c,
            format!(
                "{}.vecdot({}, {})",
                checker.slice(np),
                checker.slice(a),
                checker.slice(b)
            ),
        )
    };
    checker.report_full(&RULE,RULE.severity,c.range(),"Use numpy.vecdot on NumPy 2 or later to avoid a temporary array. It conjugates the first input.",fix);
}

fn vector(expr: &Expr) -> bool {
    matches!(expr, Expr::Name(_) | Expr::Subscript(_))
}

fn conjugated<'a>(checker: &Checker<'_>, expr: &'a Expr, np: &Expr) -> Option<&'a Expr> {
    let call = expr.as_call_expr()?;
    let func = call.func.as_attribute_expr()?;
    if func.attr.as_str() != "conj" {
        return None;
    }
    if call.arguments.is_empty() {
        Some(&func.value)
    } else if same(np, &func.value) && numpy_attr(checker, &call.func).is_some() {
        one_arg(call)
    } else {
        None
    }
}

fn squared<'a>(checker: &Checker<'_>, expr: &'a Expr, np: &Expr) -> Option<&'a Expr> {
    match expr {
        Expr::BinOp(op) if op.op == Operator::Pow && checker.slice(&*op.right) == "2" => {
            Some(&op.left)
        }
        Expr::Call(c) => {
            let func = numpy_attr(checker, &c.func)?;
            if func.attr.as_str() == "square" && same(np, &func.value) {
                one_arg(c)
            } else {
                None
            }
        }
        _ => None,
    }
}
