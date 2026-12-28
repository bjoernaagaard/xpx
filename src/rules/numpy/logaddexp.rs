use super::{argument_range, grouped_operand, numpy_attr, one_arg, same, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall, Operator, helpers::any_over_expr};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/logaddexp",
    name: "logaddexp",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use logaddexp or subtract the maximum before exponentiating.",
};

pub fn check(checker: &mut Checker<'_>, expr: &Expr) {
    let (np, x, can_fix, softmax) = match expr {
        Expr::Call(log) => {
            let Some((np, x)) = log_sum(checker, log) else {
                return;
            };
            (np, x, true, false)
        }
        Expr::BinOp(div) if div.op == Operator::Div => {
            let (Expr::Call(exp), Expr::Call(sum)) = (&*div.left, &*div.right) else {
                return;
            };
            let Some(func) = numpy_attr(checker, &exp.func) else {
                return;
            };
            let Some(x) = one_arg(exp) else { return };
            if func.attr.as_str() != "exp" {
                return;
            }
            let np = checker.slice(&*func.value);
            let Some(method) = sum.func.as_attribute_expr() else {
                return;
            };
            if method.attr.as_str() != "sum" {
                return;
            }
            let plain = member(checker, &div.right, "sum", np);
            if !(same(&method.value, &div.left)
                || (plain
                    && sum
                        .arguments
                        .find_positional(0)
                        .is_some_and(|e| same(e, &div.left))))
            {
                return;
            }
            (np, x, plain && one_arg(sum).is_some(), true)
        }
        _ => return,
    };
    if any_over_expr(x, |e| {
        matches!(e,Expr::Name(n) if n.id=="max")
            || matches!(e,Expr::Attribute(a) if a.attr.as_str()=="max")
    }) {
        return;
    }
    let fix = if can_fix && !x.is_starred_expr() && !any_over_expr(x, Expr::is_call_expr) {
        let v = grouped_operand(checker, x, x.range());
        let exp = format!("{np}.exp({v} - {np}.max({v}))");
        let text = if softmax {
            format!("{exp} / {np}.sum({exp})")
        } else {
            format!("({np}.max({v}) + {np}.log({np}.sum({exp})))")
        };
        unsafe_replacement(checker, expr, text)
    } else {
        None
    };
    let message = if softmax {
        "Exponentials can overflow in softmax. Subtract the maximum first or use scipy.special.softmax."
    } else {
        "Exponentials can overflow before taking the log. Subtract the maximum first or use scipy.special.logsumexp."
    };
    checker.report_full(&RULE, RULE.severity, expr.range(), message, fix);
}

fn member(checker: &Checker<'_>, expr: &Expr, name: &str, np: &str) -> bool {
    expr.as_call_expr()
        .and_then(|c| numpy_attr(checker, &c.func))
        .is_some_and(|a| a.attr.as_str() == name && checker.slice(&*a.value) == np)
}

fn exponential<'a>(checker: &Checker<'a>, expr: &Expr, np: &str) -> Option<&'a str> {
    if !member(checker, expr, "exp", np) {
        return None;
    }
    let c = expr.as_call_expr()?;
    let x = one_arg(c)?;
    if x.is_starred_expr() {
        return None;
    }
    // A generator can omit its own parentheses only as the sole argument.
    let range = if matches!(x, Expr::Generator(g) if !g.parenthesized) {
        c.arguments.range()
    } else {
        argument_range(checker, x, &c.arguments)
    };
    Some(checker.slice(range))
}

fn pair(checker: &mut Checker<'_>, log: &ExprCall, np: &str, a: &str, b: &str) {
    checker.report_full(
        &RULE,
        RULE.severity,
        log.range(),
        "Use logaddexp to avoid overflow and loss of precision.",
        unsafe_replacement(checker, log, format!("{np}.logaddexp({a}, {b})")),
    );
}

fn log_sum<'a, 'b>(checker: &mut Checker<'a>, log: &'b ExprCall) -> Option<(&'a str, &'b Expr)> {
    let func = numpy_attr(checker, &log.func)?;
    let arg = one_arg(log)?;
    let np = checker.slice(&*func.value);
    match func.attr.as_str() {
        "log1p" => {
            if let Some(x) = exponential(checker, arg, np) {
                pair(checker, log, np, "0", x);
            }
            return None;
        }
        "log" => {}
        _ => return None,
    }
    if let Expr::BinOp(sum) = arg
        && sum.op == Operator::Add
    {
        let left = exponential(checker, &sum.left, np);
        let right = exponential(checker, &sum.right, np);
        match (left, right) {
            (Some(a), Some(b)) => pair(checker, log, np, a, b),
            (_, Some(b)) if matches!(checker.slice(&*sum.left), "1" | "1.0") => {
                pair(checker, log, np, "0", b);
            }
            (Some(a), _) if checker.slice(&*sum.right) == "1" => pair(checker, log, np, "0", a),
            _ => {}
        }
        return None;
    }
    let inner = one_arg(arg.as_call_expr()?)?;
    if !member(checker, arg, "sum", np) || !member(checker, inner, "exp", np) {
        return None;
    }
    Some((np, one_arg(inner.as_call_expr()?)?))
}
