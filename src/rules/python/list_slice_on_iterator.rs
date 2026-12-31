use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{
    Arguments, Comprehension, Expr, ExprCall, ExprContext, ExprSubscript, Number, Operator, UnaryOp,
};
use ruff_python_semantic::{BindingKind, Modules, Scope};
use ruff_text_size::Ranged;

use super::{imported, is_builtin, is_builtin_any, range_bounds, range_iter, sole_binding};
use crate::checker::Checker;
use crate::edits::binds_or_suspends;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{
    ambiguous_class_binding, has_keyword_unpacking, is_unshadowed_builtin, last_identifier,
    lists_every_argument,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/list-slice-on-iterator",
    name: "list-slice-on-iterator",
    pack: Pack::Python,
    severity: Severity::Info,
    fix_safety: FixSafety::None,
    summary: "Slice a lazy iterator before building its collection.",
};

const MESSAGE: &str = "This slice collects the entire iterator first. If only a prefix is needed, and skipping tail side effects or errors and evaluating the stop bound up front are acceptable, apply itertools.islice before collecting it.";

pub fn check(checker: &mut Checker<'_>, sub: &ExprSubscript) {
    let (Expr::Slice(slice), Expr::Call(outer)) = (sub.slice.as_ref(), sub.value.as_ref()) else {
        return;
    };
    let (None, Some(stop), None, [producer], []) = (
        &slice.lower,
        slice.upper.as_deref(),
        &slice.step,
        &*outer.arguments.args,
        &*outer.arguments.keywords,
    ) else {
        return;
    };
    let sem = checker.semantic();
    if sub.ctx != ExprContext::Load
        || producer.is_starred_expr()
        || !matches!(producer, Expr::Generator(_) | Expr::Call(_))
        || !(matches!(last_identifier(&outer.func), Some("list" | "tuple"))
            || (outer.func.is_name_expr() && sem.seen_module(Modules::BUILTINS)))
        || sem.in_annotation()
        || sem.in_type_alias_value()
        || sem.current_scopes().any(Scope::uses_star_imports)
    {
        return;
    }
    let mut budget = 16;
    if is_builtin_any(checker, &outer.func, &["list", "tuple"])
        && match producer {
            Expr::Generator(_) => true,
            Expr::Call(c) => is_fresh_lazy_iterator_call(checker, c),
            _ => false,
        }
        && !has_unsafe_producer_effect(checker, producer)
        && is_proven_nonnegative_bound(checker, stop, &mut budget)
    {
        checker.report(&RULE, sub.range(), MESSAGE);
    }
}

fn has_unsafe_producer_effect(checker: &Checker<'_>, producer: &Expr) -> bool {
    let unsafe_comp = |gs: &[Comprehension]| {
        gs.iter().any(|c| {
            c.is_async
                || any_over_expr(&c.target, |e| {
                    matches!(e, Expr::Attribute(_) | Expr::Subscript(_))
                })
        })
    };
    binds_or_suspends(producer)
        || any_over_expr(producer, |expr| match expr {
            Expr::Generator(g) => unsafe_comp(&g.generators),
            Expr::ListComp(c) => unsafe_comp(&c.generators),
            Expr::SetComp(c) => unsafe_comp(&c.generators),
            Expr::DictComp(c) => unsafe_comp(&c.generators),
            Expr::Call(call) => {
                call.arguments.find_keyword("out").is_some()
                    || numpy_may_write(checker, call)
                    || call.arguments.find_keyword("strict").is_some_and(
                        |kw| !matches!(kw.value, Expr::BooleanLiteral(ref b) if !b.value),
                    )
                    || (has_keyword_unpacking(&call.arguments)
                        && is_builtin_any(checker, &call.func, &["zip", "map"]))
            }
            Expr::Attribute(attr) => is_mutating_attr(checker, expr, attr.attr.as_str()),
            Expr::Name(n) => ["setattr", "delattr", "setitem", "delitem"].contains(&n.id.as_str()),
            _ => false,
        })
}

// Even without out=, a ufunc can take an output buffer positionally, including
// through map. Without a signature, a second input might already be an output.
fn numpy_may_write(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let sem = checker.semantic();
    if !sem.seen_module(Modules::NUMPY) {
        return false;
    }
    let args = call.arguments.args.as_ref();
    let (func, inputs) = match args {
        [callback, rest @ ..] if sem.match_builtin_expr(&call.func, "map") => (callback, rest),
        _ => (call.func.as_ref(), args),
    };
    let func = func
        .as_name_expr()
        .and_then(|name| sem.resolve_name(name))
        .and_then(|id| sem.binding(id).statement(sem))
        .and_then(super::assignment)
        .map_or(func, |(_, value)| value);
    let Some(qualified) = sem.resolve_qualified_name(func) else {
        return false;
    };
    matches!(qualified.segments(), ["numpy", ..])
        && (inputs.len() > 1
            || !lists_every_argument(&call.arguments)
            || matches!(qualified.segments(), [.., "add" | "at"])
            || !imported(checker, func, "numpy"))
}

fn is_mutating_attr(checker: &Checker<'_>, expr: &Expr, raw: &str) -> bool {
    let trimmed = raw.trim_matches('_');
    let base = trimmed.strip_suffix("left").unwrap_or(trimmed);
    if base == "add"
        && checker
            .semantic()
            .matches_qualified_name(expr, &["operator", "add"])
        && imported(checker, expr, "operator")
    {
        return false;
    }
    raw.ends_with("_update")
        || [
            "add", "append", "clear", "delattr", "delitem", "discard", "extend",
        ]
        .contains(&base)
        || ["insert", "pop", "popitem", "remove", "reverse", "rotate"].contains(&base)
        || ["setattr", "setdefault", "setitem", "sort", "update"].contains(&base)
}

fn is_fresh_lazy_iterator_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let Some(qualified) = checker.semantic().resolve_qualified_name(&call.func) else {
        return false;
    };
    let args = &call.arguments;
    let exact = |n| args.args.len() == n && args.keywords.is_empty() && lists_every_argument(args);
    let strict_only = || {
        args.keywords
            .iter()
            .all(|kw| kw.arg.as_deref() == Some("strict"))
    };
    match qualified.segments() {
        [root @ ("" | "builtins"), m] => {
            (match *m {
                "zip" => !args.args.is_empty() && strict_only(),
                "map" => {
                    (args.args.len() >= 2 || args.args.iter().any(Expr::is_starred_expr))
                        && strict_only()
                }
                "filter" => exact(2),
                "enumerate" => {
                    valid_kw_call(args, (1, 2), Some("iterable"), &["iterable", "start"])
                }
                _ => false,
            }) && if root.is_empty() {
                is_unshadowed_builtin(checker, m) && !ambiguous_class_binding(checker, &call.func)
            } else {
                imported(checker, &call.func, "builtins")
            }
        }
        ["itertools", m] => {
            (match *m {
                "chain" => !args.args.is_empty() && args.keywords.is_empty(),
                "count" => valid_kw_call(args, (0, 2), None, &["start", "step"]),
                "repeat" => valid_kw_call(args, (1, 2), Some("object"), &["object", "times"]),
                "cycle" => exact(1),
                "filterfalse" | "takewhile" | "dropwhile" => exact(2),
                _ => false,
            }) && imported(checker, &call.func, "itertools")
        }
        ["itertools", "chain", "from_iterable"] => {
            exact(1) && imported(checker, &call.func, "itertools")
        }
        _ => false,
    }
}

fn valid_kw_call(args: &Arguments, bounds: (usize, usize), req: Option<&str>, ok: &[&str]) -> bool {
    (bounds.0..=bounds.1).contains(&args.len())
        && lists_every_argument(args)
        && req.is_none_or(|kw| !args.args.is_empty() || args.find_keyword(kw).is_some())
        && args
            .keywords
            .iter()
            .all(|kw| kw.arg.as_deref().is_some_and(|k| ok.contains(&k)))
}

fn strip_uadd(expr: &Expr) -> &Expr {
    match expr {
        Expr::UnaryOp(u) if u.op == UnaryOp::UAdd => &u.operand,
        _ => expr,
    }
}

fn is_proven_nonnegative_bound(checker: &Checker<'_>, expr: &Expr, budget: &mut u8) -> bool {
    if *budget == 0 {
        return false;
    }
    *budget -= 1;
    if let Expr::NumberLiteral(num) = strip_uadd(expr) {
        return matches!(&num.value, Number::Int(int) if int.as_i64().is_some());
    }
    match expr {
        Expr::Call(call)
            if call.arguments.keywords.is_empty()
                && call.arguments.args.len() <= usize::from(*budget)
                && lists_every_argument(&call.arguments) =>
        {
            let args = &call.arguments.args;
            (args.len() == 1 && is_builtin(checker, &call.func, "len"))
                || (args.len() >= 2
                    && is_builtin_any(checker, &call.func, &["min", "max"])
                    && args
                        .iter()
                        .all(|arg| is_proven_nonnegative_bound(checker, arg, budget)))
        }
        Expr::BinOp(binop) => {
            matches!(binop.op, Operator::FloorDiv | Operator::Mod)
                && matches!(strip_uadd(&binop.right), Expr::NumberLiteral(n) if matches!(&n.value, Number::Int(i) if i.as_i64() != Some(0)))
                && is_proven_nonnegative_bound(checker, &binop.left, budget)
        }
        Expr::Name(_) => bound_from_name(checker, expr, budget),
        _ => false,
    }
}

fn bound_from_name(checker: &Checker<'_>, expr: &Expr, budget: &mut u8) -> bool {
    let Some(id) = sole_binding(checker, expr) else {
        return false;
    };
    let sem = checker.semantic();
    let binding = sem.binding(id);
    match binding.kind {
        BindingKind::Assignment => binding
            .statement(sem)
            .and_then(super::assignment)
            .is_some_and(|(_, rhs)| {
                checker.with_eval_scope(binding.scope, || {
                    is_proven_nonnegative_bound(checker, rhs, budget)
                })
            }),
        BindingKind::LoopVar => range_iter(checker, binding)
            .and_then(|iter| range_bounds(checker, iter))
            .is_some_and(|(stop, start)| {
                is_proven_nonnegative_bound(checker, stop, budget)
                    && start.is_none_or(|s| is_proven_nonnegative_bound(checker, s, budget))
            }),
        _ => false,
    }
}
