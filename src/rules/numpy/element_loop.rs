use super::{has_comment, numpy_attr, one_arg, same, suite};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{
    CmpOp, Expr, ExprSubscript, Operator, Stmt,
    helpers::{any_over_body, any_over_expr},
};
use ruff_text_size::Ranged;
use ruff_text_size::TextRange;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/element-loop",
    name: "element-loop",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Compute array elements together instead of looping in Python.",
};

pub fn check<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    let (index, write) = match stmt {
        Stmt::For(f) if !f.is_async => {
            let Some(iter) = f.iter.as_call_expr() else {
                return;
            };
            let name = numpy_attr(checker, &iter.func).map(|a| a.attr.as_str());
            if matches!(name, Some("nditer" | "ndenumerate")) {
                if !any_over_expr(
                    &f.iter,
                    |e| matches!(e, Expr::StringLiteral(s) if s.value.to_str().contains("external_loop")),
                ) && !any_over_body(&f.body, |e| unsupported(checker, e))
                {
                    checker.report(
                        &RULE,
                        stmt.range(),
                        "Compute on whole arrays instead of iterating over individual NumPy elements.",
                    );
                }
                return;
            }
            if !matches!(name, Some("arange" | "ndindex"))
                && !checker.semantic().match_builtin_expr(&iter.func, "range")
            {
                return;
            }
            let [Stmt::Assign(a)] = f.body.as_slice() else {
                return;
            };
            (&*f.target, a)
        }
        Stmt::While(w) => {
            let Expr::Compare(test) = &*w.test else {
                return;
            };
            let [index, _] = test.operands.as_ref() else {
                return;
            };
            let [Stmt::Assign(a), Stmt::AugAssign(step)] = w.body.as_slice() else {
                return;
            };
            if test.ops.as_ref() != [CmpOp::Lt]
                || step.op != Operator::Add
                || !same(&step.target, index)
                || checker.slice(&*step.value) != "1"
            {
                return;
            }
            (index, a)
        }
        _ => return,
    };
    let [Expr::Subscript(out)] = write.targets.as_slice() else {
        return;
    };
    if !index.is_name_expr()
        || !indexed(out, index)
        || !arithmetic(checker, &write.value, &out.value)
    {
        return;
    }
    if !initialized(checker, &out.value)
        && !any_over_expr(
            &write.value,
            |e| matches!(e, Expr::Call(c) if numpy_attr(checker, &c.func).is_some()),
        )
    {
        return;
    }
    let fix = vectorize(checker, stmt, index, out, &write.value);
    checker.report_full(
        &RULE,
        RULE.severity,
        stmt.range(),
        "Compute this expression on whole arrays instead of writing one element per iteration.",
        fix,
    );
}

fn indexed(out: &ExprSubscript, index: &Expr) -> bool {
    if !matches!(&*out.value, Expr::Name(_) | Expr::Attribute(_)) {
        return false;
    }
    let valid = |e: &Expr| {
        !any_over_expr(e, |v| {
            matches!(
                v,
                Expr::Slice(_)
                    | Expr::Subscript(_)
                    | Expr::Call(_)
                    | Expr::Tuple(_)
                    | Expr::List(_)
                    | Expr::Dict(_)
            )
        })
    };
    match &*out.slice {
        Expr::Tuple(t) if !t.parenthesized => {
            t.elts.iter().all(valid) && t.elts.iter().any(|e| same(e, index))
        }
        e => same(e, index),
    }
}

fn initialized(checker: &Checker<'_>, out: &Expr) -> bool {
    let mut stmts = checker.semantic().current_statements().peekable();
    while let Some(stmt) = stmts.next() {
        if !matches!(stmt, Stmt::For(_) | Stmt::While(_)) {
            break;
        }
        let Some(siblings) = suite(checker, stmt, stmts.peek().copied()) else {
            continue;
        };
        for sibling in siblings.iter().take_while(|s| s.start() < stmt.start()) {
            if let Stmt::Assign(a) = sibling
                && let [target] = a.targets.as_slice()
                && same(target, out)
                && let Expr::Call(c) = &*a.value
                && numpy_attr(checker, &c.func).is_some()
            {
                return true;
            }
        }
    }
    false
}

fn arithmetic(checker: &Checker<'_>, rhs: &Expr, out: &Expr) -> bool {
    !any_over_expr(rhs, |e| {
        same(e, out)
            || unsupported(checker, e)
            || match e {
                Expr::StringLiteral(_)
                | Expr::FString(_)
                | Expr::BytesLiteral(_)
                | Expr::Slice(_)
                | Expr::Tuple(_)
                | Expr::List(_)
                | Expr::Dict(_) => true,
                Expr::Subscript(s) => {
                    any_over_expr(&s.value, Expr::is_subscript_expr)
                        || any_over_expr(&s.slice, Expr::is_subscript_expr)
                }
                _ => false,
            }
    })
}

fn unsupported(checker: &Checker<'_>, e: &Expr) -> bool {
    match e {
        Expr::Lambda(_) | Expr::ListComp(_) | Expr::Generator(_) => true,
        Expr::Call(c) => !elementwise(checker, &c.func),
        _ => false,
    }
}

fn elementwise(checker: &Checker<'_>, func: &Expr) -> bool {
    let Expr::Attribute(a) = func else {
        return matches!(
            checker.semantic().resolve_builtin_symbol(func),
            Some("abs" | "min" | "max")
        );
    };
    let name = a.attr.as_str();
    let common = matches!(
        name,
        "sqrt"
            | "cbrt"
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
            | "hypot"
            | "sinh"
            | "cosh"
            | "tanh"
            | "floor"
            | "ceil"
            | "trunc"
            | "fabs"
            | "degrees"
            | "radians"
            | "fmod"
    );
    if numpy_attr(checker, func).is_some() {
        common
            || matches!(
                name,
                "square"
                    | "arcsin"
                    | "arccos"
                    | "arctan"
                    | "arctan2"
                    | "arcsinh"
                    | "arccosh"
                    | "arctanh"
                    | "rint"
                    | "round"
                    | "sign"
                    | "abs"
                    | "absolute"
                    | "power"
                    | "maximum"
                    | "minimum"
                    | "fmax"
                    | "fmin"
                    | "where"
                    | "clip"
                    | "isnan"
                    | "isfinite"
                    | "isinf"
                    | "deg2rad"
                    | "rad2deg"
                    | "logaddexp"
                    | "mod"
                    | "remainder"
            )
    } else {
        (common
            || matches!(
                name,
                "asin"
                    | "acos"
                    | "atan"
                    | "atan2"
                    | "asinh"
                    | "acosh"
                    | "atanh"
                    | "pow"
                    | "copysign"
            ))
            && super::resolves_to(checker, &a.value, "math")
            && checker
                .semantic()
                .matches_qualified_name(&a.value, &["math"])
    }
}

// Only replace a full traversal. Partial bounds and loop-carried indices need review.
fn vectorize<'a>(
    checker: &Checker<'a>,
    stmt: &'a Stmt,
    index: &Expr,
    out: &ExprSubscript,
    rhs: &Expr,
) -> Option<ruff_diagnostics::Fix> {
    let Stmt::For(f) = stmt else { return None };
    let iter = f.iter.as_call_expr()?;
    let len = one_arg(iter)?.as_call_expr()?;
    let input = one_arg(len)?;
    if !f.orelse.is_empty()
        || !same(index, &out.slice)
        || !checker.semantic().match_builtin_expr(&iter.func, "range")
        || !checker.semantic().match_builtin_expr(&len.func, "len")
    {
        return None;
    }
    let mut ranges = Vec::new();
    let mut found = false;
    if any_over_expr(rhs, |e| match e {
        Expr::Subscript(s)
            if same(&s.slice, index) && matches!(&*s.value, Expr::Name(_) | Expr::Attribute(_)) =>
        {
            found |= same(input, &s.value);
            ranges.push((s.range(), checker.slice(&*s.value)));
            false
        }
        Expr::Call(c) => numpy_attr(checker, &c.func).is_none(),
        _ => same(e, index) && !ranges.iter().any(|(r, _)| r.contains_range(e.range())),
    }) || !found
    {
        return None;
    }
    let mut text = checker.slice(rhs).to_owned();
    ranges.sort_unstable_by_key(|(r, _)| r.start());
    let mut end = rhs.end();
    for (range, replacement) in ranges.into_iter().rev() {
        if range.end() > end {
            return None;
        }
        end = range.start();
        text.replace_range(
            usize::from(range.start() - rhs.start())..usize::from(range.end() - rhs.start()),
            replacement,
        );
    }
    let name = checker.slice(&*out.value);
    let previous =
        suite(checker, stmt, checker.semantic().current_statement_parent())?.previous_sibling();
    let (range, target) = if let Some(Stmt::Assign(a)) = previous
        && matches!(a.targets.as_slice(), [x] if same(x, &out.value))
        && let Expr::Call(c) = &*a.value
        && numpy_attr(checker, &c.func).is_some_and(|attr| {
            matches!(
                attr.attr.as_str(),
                "zeros_like" | "empty_like" | "ones_like"
            )
        })
        && one_arg(c).is_some_and(|arg| same(arg, input))
    {
        (TextRange::new(a.start(), stmt.end()), name.to_owned())
    } else {
        (stmt.range(), format!("{name}[:]"))
    };
    if text.contains(['\n', '\r']) || has_comment(checker, rhs) {
        return None;
    }
    let mut replacement = format!("{target} = {text}");
    match checker.indexer().comment_ranges().comments_in_range(range) {
        [] => {}
        [comment] if comment.start() >= iter.end() && comment.end() <= out.start() => {
            replacement.push_str("  ");
            replacement.push_str(checker.slice(*comment));
        }
        _ => return None,
    }
    Some(ruff_diagnostics::Fix::unsafe_edit(
        ruff_diagnostics::Edit::range_replacement(replacement, range),
    ))
}
