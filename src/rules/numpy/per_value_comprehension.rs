use super::{
    argument_range, elementwise, imported_as, numpy_attr, numpy_fix, one_arg, resolves_to,
    unsafe_replacement,
};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{CmpOp, Expr, ExprCall, Operator, Stmt, UnaryOp, helpers::any_over_expr};
use ruff_text_size::Ranged;
use ruff_text_size::TextRange;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/per-value-comprehension",
    name: "per-value-comprehension",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Apply elementwise arithmetic to the whole array.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    if name == "map" {
        check_map(checker, call);
        return;
    }
    let Some(Expr::ListComp(list)) = one_arg(call) else {
        return;
    };
    let [g] = list.generators.as_slice() else {
        return;
    };
    let Some(target) = g.target.as_name_expr() else {
        return;
    };
    if g.is_async
        || !g.ifs.is_empty()
        || matches!(&g.iter,Expr::Attribute(a) if matches!(a.attr.as_str(),"shape"|"strides"))
    {
        return;
    }
    let Some(make) = numpy_attr(checker, &call.func) else {
        return;
    };
    let Some((reads, can_fix)) = arithmetic(checker, &list.elt, target.id.as_str()) else {
        return;
    };
    let np = checker.slice(&*make.value);
    let fix = if can_fix && let Some(input) = vector(checker, &g.iter, np) {
        let body = &*list.elt;
        let mut text = checker.slice(body).to_owned();
        for r in reads.into_iter().rev() {
            text.replace_range(
                usize::from(r.start() - body.start())..usize::from(r.end() - body.start()),
                &input,
            );
        }
        if !loose(checker, call) || text.contains(['\n', '\r']) {
            text = format!("({text})");
        }
        unsafe_replacement(checker, call, text)
    } else {
        None
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "This comprehension runs Python once per value. Apply the expression to the whole array.",
        fix,
    );
}

fn arithmetic(checker: &Checker<'_>, body: &Expr, target: &str) -> Option<(Vec<TextRange>, bool)> {
    let uses_target = |e: &Expr| matches!(e,Expr::Name(n) if n.id.as_str()==target);
    if uses_target(body) {
        return None;
    }
    let mut reads = Vec::new();
    let mut can_fix = true;
    let mut callee = None;
    let unsupported = any_over_expr(body, |e| {
        match e {
            Expr::Lambda(_)
            | Expr::ListComp(_)
            | Expr::DictComp(_)
            | Expr::SetComp(_)
            | Expr::Generator(_)
            | Expr::StringLiteral(_)
            | Expr::BytesLiteral(_)
            | Expr::FString(_)
            | Expr::TString(_)
            | Expr::Slice(_)
            | Expr::Tuple(_)
            | Expr::List(_)
            | Expr::Set(_)
            | Expr::Dict(_)
            | Expr::Subscript(_)
            | Expr::Named(_)
            | Expr::Yield(_)
            | Expr::YieldFrom(_)
            | Expr::Await(_)
            | Expr::Starred(_) => return true,
            Expr::Compare(c) => {
                if c.ops
                    .iter()
                    .any(|op| matches!(op, CmpOp::In | CmpOp::NotIn | CmpOp::Is | CmpOp::IsNot))
                {
                    return true;
                }
                can_fix &= c.ops.len() == 1;
            }
            Expr::BinOp(b) => {
                return b.op == Operator::MatMult
                    || b.op == Operator::Pow && any_over_expr(&b.right, uses_target);
            }
            Expr::Attribute(a) => return Some(a.range()) != callee || a.attr.as_str() == "where",
            Expr::Call(c) => {
                if !elementwise(checker, &c.func) || any_over_expr(&c.func, uses_target) {
                    return true;
                }
                callee = Some(c.func.range());
                can_fix &= numpy_attr(checker, &c.func).is_some()
                    || checker.semantic().match_builtin_expr(&c.func, "abs");
            }
            Expr::If(_) | Expr::BoolOp(_) => can_fix = false,
            Expr::UnaryOp(u) if u.op == UnaryOp::Not => can_fix = false,
            _ if uses_target(e) => reads.push(e.range()),
            _ => {}
        }
        false
    });
    if unsupported || reads.is_empty() {
        return None;
    }
    reads.sort_unstable_by_key(Ranged::start);
    Some((reads, can_fix))
}

fn vector(checker: &Checker<'_>, iter: &Expr, np: &str) -> Option<String> {
    if matches!(iter, Expr::Name(_) | Expr::Attribute(_)) {
        return Some(format!("{np}.asarray({})", checker.slice(iter)));
    }
    let c = iter.as_call_expr()?;
    if !checker.semantic().match_builtin_expr(&c.func,"range") || c.arguments.iter_source_order().any(|a| {
        any_over_expr(a.value(),|e| {
            matches!(e,Expr::Call(inner) if !checker.semantic().match_builtin_expr(&inner.func,"len"))
        })
    }) {
        return None;
    }
    Some(format!("{np}.arange{}", checker.slice(&c.arguments)))
}

fn loose(checker: &Checker<'_>, call: &ExprCall) -> bool {
    match checker.semantic().current_expression_parent() {
        Some(Expr::Call(parent)) => parent.arguments.range().contains_range(call.range()),
        Some(Expr::Tuple(_)) => true,
        None => matches!(
            checker.semantic().current_statement(),
            Stmt::Assign(_) | Stmt::AnnAssign(_) | Stmt::AugAssign(_) | Stmt::Return(_)
        ),
        _ => false,
    }
}

fn check_map(checker: &mut Checker<'_>, call: &ExprCall) {
    let [func, items] = &*call.arguments.args else {
        return;
    };
    let Some(attr) = func.as_attribute_expr() else {
        return;
    };
    let name = attr.attr.as_str();
    if !call.arguments.keywords.is_empty()
        || matches!(items, Expr::Tuple(_) | Expr::List(_) | Expr::Starred(_))
        || !checker.semantic().match_builtin_expr(&call.func, "map")
        || !matches!(
            name,
            "sqrt"
                | "cbrt"
                | "square"
                | "exp"
                | "exp2"
                | "expm1"
                | "log"
                | "log2"
                | "log10"
                | "log1p"
                | "sin"
                | "cos"
                | "tan"
                | "arcsin"
                | "arccos"
                | "arctan"
                | "asin"
                | "acos"
                | "atan"
                | "sinh"
                | "cosh"
                | "tanh"
                | "arcsinh"
                | "arccosh"
                | "arctanh"
                | "asinh"
                | "acosh"
                | "atanh"
                | "floor"
                | "ceil"
                | "trunc"
                | "rint"
                | "sign"
                | "abs"
                | "absolute"
                | "fabs"
                | "isnan"
                | "isfinite"
                | "isinf"
                | "degrees"
                | "radians"
                | "deg2rad"
                | "rad2deg"
        )
    {
        return;
    }
    let namespace = if numpy_attr(checker, func).is_some() {
        Some(checker.slice(&*attr.value))
    } else if resolves_to(checker, &attr.value, "math")
        && checker
            .semantic()
            .matches_qualified_name(&attr.value, &["math"])
    {
        None
    } else {
        return;
    };
    let np = namespace.unwrap_or_else(|| {
        if imported_as(checker, "numpy", &["numpy"]) && !imported_as(checker, "np", &["numpy"]) {
            "numpy"
        } else {
            "np"
        }
    });
    let input = checker.slice(argument_range(checker, items, &call.arguments));
    let fix = numpy_fix(
        checker,
        call.range(),
        namespace,
        "",
        &format!("{name}({np}.asarray({input}))"),
    );
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "Call the NumPy function on the whole array instead of mapping over individual values.",
        fix,
    );
}
