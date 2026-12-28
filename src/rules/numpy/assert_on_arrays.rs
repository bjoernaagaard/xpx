use ruff_python_ast::{CmpOp, Expr, ExprCall, StmtAssert};
use ruff_text_size::Ranged;

use super::{argument_range, numpy_attr, numpy_fix};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/assert-on-arrays",
    name: "assert-on-arrays",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use NumPy testing assertions to show differing elements.",
};

pub fn check(checker: &mut Checker<'_>, stmt: &StmtAssert) {
    let Expr::Call(call) = &*stmt.test else {
        return;
    };
    let Expr::Attribute(attr) = &*call.func else {
        return;
    };
    let name = attr.attr.as_str();
    if !matches!(name, "all" | "array_equal" | "allclose") {
        return;
    }
    let method = name == "all" && call.arguments.is_empty();
    let namespace = if method {
        None
    } else {
        let Some(np) = numpy_attr(checker, &call.func) else {
            return;
        };
        Some(checker.slice(&*np.value))
    };
    let pair = if name == "all" {
        let comparison = if method {
            Some(&*attr.value)
        } else if call.arguments.len() == 1 {
            call.arguments.find_positional(0)
        } else {
            None
        };
        let Some(Expr::Compare(c)) = comparison else {
            return;
        };
        let ([CmpOp::Eq], [a, b]) = (&*c.ops, &*c.operands) else {
            return;
        };
        Some((checker.slice(a), checker.slice(b)))
    } else {
        let args = &call.arguments;
        args.find_positional(0)
            .zip(args.find_positional(1))
            .map(|(a, b)| {
                (
                    checker.slice(argument_range(checker, a, args)),
                    checker.slice(argument_range(checker, b, args)),
                )
            })
    };
    let fix = pair.and_then(|(a, b)| {
        let message = match stmt.msg.as_deref() {
            Some(m @ (Expr::StringLiteral(_) | Expr::FString(_) | Expr::BytesLiteral(_))) => {
                format!(", err_msg={}", checker.slice(m))
            }
            Some(_) => return None,
            None => String::new(),
        };
        let text = match name {
            "allclose" => {
                if !message.is_empty() && call.arguments.len() != 2 {
                    return None;
                }
                let (rtol, atol) = tolerances(checker, call)?;
                format!(
                    "testing.assert_allclose({a}, {b}, rtol={rtol}, atol={atol}, equal_nan=False{message})"
                )
            }
            "array_equal" if call.arguments.len() != 2 => return None,
            _ => format!("testing.assert_array_equal({a}, {b}{message})"),
        };
        numpy_fix(checker, stmt.range(), namespace, "", &text)
    });
    let helper = if name == "allclose" {
        "assert_allclose with the same tolerances"
    } else {
        "assert_array_equal"
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        stmt.range(),
        format!(
            "Use numpy.testing.{helper} to show the differing elements when the assertion fails."
        ),
        fix,
    );
}

fn tolerances<'a>(checker: &Checker<'a>, call: &ExprCall) -> Option<(&'a str, &'a str)> {
    let args = &call.arguments;
    let rtol = args.find_argument_value("rtol", 2);
    let atol = args.find_argument_value("atol", 3);
    if args.len() != 2 + usize::from(rtol.is_some()) + usize::from(atol.is_some()) {
        return None;
    }
    Some((
        rtol.map_or("1e-05", |e| checker.slice(argument_range(checker, e, args))),
        atol.map_or("1e-08", |e| checker.slice(argument_range(checker, e, args))),
    ))
}
