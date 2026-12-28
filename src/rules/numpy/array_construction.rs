use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    Expr, ExprBinOp, ExprCall, Number, Operator, UnaryOp, helpers::any_over_expr,
};
use ruff_text_size::Ranged;

use super::{argument_range, has_comment, numpy_attr};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/array-construction",
    name: "array-construction",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Build arrays directly with arange, full or a constructor dtype.",
};

pub fn check(checker: &mut Checker<'_>, expr: &Expr) {
    let result = match expr {
        Expr::BinOp(bin) if bin.op == Operator::Mult => scaled(checker, bin),
        Expr::Call(call) => construction(checker, call),
        _ => None,
    };
    if let Some((mut replacement, safety)) = result {
        let range = expr.range();
        let bytes = checker.source().as_bytes();
        let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
        let start = usize::from(range.start());
        if start > 0
            && bytes.get(start - 1).is_some_and(|&b| is_ident(b))
            && replacement.as_bytes().first().is_some_and(|&b| is_ident(b))
        {
            replacement.insert(0, ' ');
        }
        let end = usize::from(range.end());
        if bytes.get(end).is_some_and(|&b| is_ident(b))
            && replacement.as_bytes().last().is_some_and(|&b| is_ident(b))
        {
            replacement.push(' ');
        }
        let edit = Edit::range_replacement(replacement, range);
        let fix = (!has_comment(checker, expr)).then(|| {
            if safety == FixSafety::Safe {
                Fix::safe_edit(edit)
            } else {
                Fix::unsafe_edit(edit)
            }
        });
        checker.report_full(
        &RULE, RULE.severity, range,
        "Build the result directly with arange, full or a dtype argument to avoid an intermediate allocation.",
        fix,
    );
    }
}

fn construction(checker: &Checker<'_>, call: &ExprCall) -> Option<(String, FixSafety)> {
    let arg = single(call)?;
    let Expr::Attribute(attr) = &*call.func else {
        return None;
    };
    if attr.attr.as_str() == "astype" {
        return cast(checker, attr.value.as_call_expr()?, arg);
    }
    if !matches!(attr.attr.as_str(), "array" | "asarray") {
        return None;
    }
    let np = checker.slice(&*numpy_attr(checker, &call.func)?.value);
    let text = match arg {
        Expr::Call(inner) => {
            let range = if checker.semantic().match_builtin_expr(&inner.func, "list") {
                single(inner)?.as_call_expr()?
            } else {
                inner
            };
            if !checker.semantic().match_builtin_expr(&range.func, "range") {
                return None;
            }
            format!("{np}.arange{}", checker.slice(&range.arguments))
        }
        Expr::BinOp(bin) if bin.op == Operator::Mult => {
            let (item, count) = sides(bin).find_map(|(list, count)| {
                let [item] = list.as_list_expr()?.elts.as_slice() else {
                    return None;
                };
                (numeric(item) || item.is_boolean_literal_expr()).then_some((item, count))
            })?;
            format!(
                "{np}.full({}, {})",
                checker.slice(count),
                checker.slice(item)
            )
        }
        _ => return None,
    };
    Some((text, FixSafety::Unsafe))
}

fn single(call: &ExprCall) -> Option<&Expr> {
    if call.arguments.len() != 1 {
        return None;
    }
    call.arguments.find_positional(0)
}

fn sides(bin: &ExprBinOp) -> impl Iterator<Item = (&Expr, &Expr)> {
    [(&*bin.left, &*bin.right), (&*bin.right, &*bin.left)].into_iter()
}

fn numeric(expr: &Expr) -> bool {
    let expr = match expr {
        Expr::UnaryOp(unary) if unary.op == UnaryOp::USub => &*unary.operand,
        _ => expr,
    };
    matches!(expr,Expr::NumberLiteral(n) if matches!(n.value,Number::Int(_)|Number::Float(_)))
}

fn scaled(checker: &Checker<'_>, bin: &ExprBinOp) -> Option<(String, FixSafety)> {
    let (ones, factor) = sides(bin).find(|(_, value)| numeric(value))?;
    let call = ones.as_call_expr()?;
    let attr = numpy_attr(checker, &call.func)?;
    if attr.attr.as_str() != "ones" {
        return None;
    }
    let np = checker.slice(&*attr.value);
    let shape = single(call)?;
    if shape.is_generator_expr() {
        return None;
    }
    let shape = checker.slice(argument_range(checker, shape, &call.arguments));
    Some((
        format!(
            "{np}.full({shape}, {}, dtype={np}.float64)",
            checker.slice(factor)
        ),
        FixSafety::Unsafe,
    ))
}

fn cast(checker: &Checker<'_>, call: &ExprCall, dtype: &Expr) -> Option<(String, FixSafety)> {
    let attr = numpy_attr(checker, &call.func)?;
    let args = &call.arguments;
    let safety = match attr.attr.as_str() {
        "zeros" | "ones" if single(call).is_some() => FixSafety::Safe,
        "arange"
            if args.keywords.is_empty()
                && !args.args.is_empty()
                && args.args.len() <= 3
                && !args.args.iter().any(|arg| {
                    any_over_expr(arg, |e| match e {
                        Expr::NumberLiteral(n) => matches!(n.value, Number::Float(_)),
                        Expr::BinOp(bin) => bin.op == Operator::Div,
                        Expr::Call(c) => {
                            !c.arguments.keywords.is_empty()
                                || !checker.semantic().match_builtin_expr(&c.func, "len")
                        }
                        Expr::Starred(_) | Expr::Generator(_) => true,
                        _ => false,
                    })
                }) =>
        {
            FixSafety::Unsafe
        }
        _ => return None,
    };
    if !supported(checker, dtype, safety) {
        return None;
    }
    let first = args.args.first()?;
    let last = args.args.last()?;
    if first.is_generator_expr() {
        return None;
    }
    let values = checker.slice(ruff_text_size::TextRange::new(
        argument_range(checker, first, args).start(),
        argument_range(checker, last, args).end(),
    ));
    Some((
        format!(
            "{}({values}, dtype={})",
            checker.slice(&*call.func),
            checker.slice(dtype)
        ),
        safety,
    ))
}

fn supported(checker: &Checker<'_>, dtype: &Expr, safety: FixSafety) -> bool {
    let wide = safety == FixSafety::Safe;
    let common = |s: &str| {
        matches!(s, "float32" | "float64" | "int16" | "int32" | "int64")
            || wide
                && matches!(
                    s,
                    "float16"
                        | "int8"
                        | "uint8"
                        | "uint16"
                        | "uint32"
                        | "uint64"
                        | "bool"
                        | "complex64"
                        | "complex128"
                )
    };
    match dtype {
        Expr::Name(n) => {
            let name = n.id.as_str();
            (matches!(name, "float" | "int") || wide && matches!(name, "bool" | "complex"))
                && checker.semantic().match_builtin_expr(dtype, name)
        }
        Expr::Attribute(a) if numpy_attr(checker, dtype).is_some() => {
            let name = a.attr.as_str();
            common(name)
                || matches!(name, "intp" | "double" | "single" | "longlong")
                || wide && matches!(name, "uintp" | "bool_")
        }
        Expr::StringLiteral(s) => {
            let name = s.value.to_str();
            common(name)
                || matches!(name, "f4" | "f8" | "i2" | "i4" | "i8")
                || wide && matches!(name, "f2" | "i1" | "u1" | "u2" | "u4" | "u8")
        }
        _ => false,
    }
}
