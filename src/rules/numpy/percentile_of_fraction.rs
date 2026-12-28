use super::{numpy_attr, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall, Number};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/percentile-of-fraction",
    name: "percentile-of-fraction",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use quantile when the input describes fractions rather than percentages.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let [a, q] = &*call.arguments.args else {
        return;
    };
    if a.is_starred_expr() || !call.arguments.keywords.is_empty() || !fractions(checker, q) {
        return;
    }
    let Some(func) = numpy_attr(checker, &call.func) else {
        return;
    };
    let new = if name == "percentile" {
        "quantile"
    } else {
        "nanquantile"
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        format!("{name} expects percentages between 0 and 100. Use {new} for fractions."),
        unsafe_replacement(checker, &func.attr, new.to_owned()),
    );
}

fn fractions(checker: &Checker<'_>, q: &Expr) -> bool {
    let values = match q {
        Expr::List(l) => &*l.elts,
        Expr::Tuple(t) => &*t.elts,
        _ => return fraction(checker, q),
    };
    values.iter().any(|e| fraction(checker, e))
        && !values.iter().any(|e| match e {
            Expr::NumberLiteral(_) => !fraction(checker, e),
            Expr::Name(_)
            | Expr::Attribute(_)
            | Expr::Call(_)
            | Expr::UnaryOp(_)
            | Expr::BinOp(_)
            | Expr::Subscript(_) => true,
            _ => false,
        })
}

fn fraction(checker: &Checker<'_>, e: &Expr) -> bool {
    matches!(e,Expr::NumberLiteral(n) if matches!(n.value,Number::Float(_)))
        && checker
            .slice(e)
            .split_once('.')
            .is_some_and(|(whole, tail)| {
                whole.bytes().all(|b| b == b'0')
                    && tail.bytes().all(|b| b.is_ascii_digit())
                    && tail.bytes().any(|b| b != b'0')
            })
}
