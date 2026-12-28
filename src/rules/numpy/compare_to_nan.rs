use ruff_python_ast::{CmpOp, Expr, ExprCompare};
use ruff_python_semantic::Modules;
use ruff_text_size::Ranged;

use super::{numpy_attr, numpy_fix, resolves_to};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/compare-to-nan",
    name: "compare-to-nan",
    pack: Pack::Numpy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Test for NaN with numpy.isnan.",
};

pub fn check(checker: &mut Checker<'_>, comparison: &ExprCompare) {
    let ([op], [left, right]) = (&*comparison.ops, &*comparison.operands) else {
        return;
    };
    let (namespace, value, prefix, suffix) = match op {
        CmpOp::Eq | CmpOp::NotEq => {
            let Some((namespace, value)) = nan_operand(checker, left, right) else {
                return;
            };
            if checker.semantic().seen_module(Modules::PANDAS) || in_assertion(checker) {
                return;
            }
            (
                namespace,
                value,
                if *op == CmpOp::Eq { "" } else { "~" },
                "",
            )
        }
        CmpOp::In | CmpOp::NotIn => {
            let (Some(np), Expr::Call(call)) = (numpy_nan(checker, left), right) else {
                return;
            };
            if !resolves_to(checker, &call.func, "numpy")
                || !matches!(
                    checker
                        .semantic()
                        .resolve_qualified_name(&call.func)
                        .as_ref()
                        .map(ruff_python_ast::name::QualifiedName::segments),
                    Some(["numpy", _, ..])
                )
            {
                return;
            }
            (
                Some(np),
                right,
                if *op == CmpOp::In { "" } else { "not " },
                ".any()",
            )
        }
        _ => return,
    };
    let text = format!("isnan({}){suffix}", checker.slice(value));
    let fix = numpy_fix(checker, comparison.range(), namespace, prefix, &text);
    checker.report_full(
        &RULE,
        RULE.severity,
        comparison.range(),
        "NaN is unequal to every value, including itself. Test for it with numpy.isnan.",
        fix,
    );
}

fn nan_operand<'a>(
    checker: &Checker<'_>,
    left: &'a Expr,
    right: &'a Expr,
) -> Option<(Option<&'a str>, &'a Expr)> {
    for (nan, value) in [(right, left), (left, right)] {
        if let Some(np) = numpy_nan(checker, nan) {
            return Some((Some(np), value));
        }
        let other = match nan {
            Expr::Attribute(a) if a.attr.as_str() == "nan" => {
                resolves_to(checker, nan, "math")
                    && checker
                        .semantic()
                        .matches_qualified_name(nan, &["math", "nan"])
            }
            Expr::Call(c)
                if c.arguments.len() == 1
                    && checker.semantic().match_builtin_expr(&c.func, "float") =>
            {
                matches!(c.arguments.find_positional(0),Some(Expr::StringLiteral(s)) if matches!(s.value.to_str(),"nan"|"NaN"|"NAN"))
            }
            _ => false,
        };
        if other {
            return Some((None, value));
        }
    }
    None
}

fn numpy_nan<'a>(checker: &Checker<'_>, expr: &'a Expr) -> Option<&'a str> {
    let Expr::Attribute(a) = expr else {
        return None;
    };
    if a.attr.as_str() != "nan" {
        return None;
    }
    numpy_attr(checker, expr)?
        .value
        .as_name_expr()
        .map(|n| n.id.as_str())
}

fn in_assertion(checker: &Checker<'_>) -> bool {
    checker.semantic().current_expressions().any(|e| {
        let Expr::Call(call) = e else {
            return false;
        };
        let name = match &*call.func {
            Expr::Name(n) => n.id.as_str(),
            Expr::Attribute(a) => a.attr.as_str(),
            _ => return false,
        };
        name.starts_with("assert")
    })
}
