use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{BoolOp, CmpOp, Expr, Parameters, Stmt, comparable::ComparableExpr};
use ruff_python_semantic::ScopeKind;
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/parameter-alias",
    name: "parameter-alias",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use one canonical parameter name instead of falling back to an alias.",
};

const PARAMETER: &str = "Falling back from parameter $P1 to parameter $P2 keeps a legacy parameter alias alive. Keep one canonical parameter name and update callers.";
const KEYWORD: &str = "Falling back to $KW.pop($KEY, ...) keeps a legacy keyword parameter alias alive. Keep one canonical parameter name and update callers.";
const CHAIN: &str = "Chaining $KW.pop($K1, None) or $KW.pop($K2, ...) keeps a legacy keyword alias alive and skips falsy values. Accept one canonical keyword name.";

pub fn check(checker: &mut Checker<'_>, expr: &Expr) {
    if let Expr::BoolOp(op) = expr
        && op.op == BoolOp::Or
        && let [first @ Expr::Call(_), second @ Expr::Call(_)] = op.values.as_slice()
    {
        chain(checker, expr, first, second);
        return;
    }
    let sem = checker.semantic();
    let ScopeKind::Function(func) = sem.current_scope().kind else {
        return;
    };
    let params = &func.parameters;
    match sem.current_statement() {
        Stmt::Assign(a) if a.value.range() == expr.range() => {
            let Some(Expr::Name(n)) = a.targets.last() else {
                return;
            };
            if let Some(value) = fallback(expr, &n.id)
                && let Some(message) = alias(checker, params, &n.id, value)
            {
                checker.report(&RULE, TextRange::new(n.start(), a.end()), message);
            }
        }
        Stmt::If(stmt)
            if stmt.test.range() == expr.range() && stmt.elif_else_clauses.is_empty() =>
        {
            let Some((name, CmpOp::Is)) = none_test(expr) else {
                return;
            };
            for s in &stmt.body {
                let Some((target, value)) = super::assignment(s) else {
                    continue;
                };
                if name == target
                    && s.is_assign_stmt()
                    && (!value.is_name_expr()
                        || stmt.body.iter().all(|s| {
                            matches!(
                                s,
                                Stmt::Expr(_)
                                    | Stmt::Assign(_)
                                    | Stmt::AnnAssign(_)
                                    | Stmt::AugAssign(_)
                            )
                        }))
                    && let Some(message) = alias(checker, params, name, value)
                {
                    checker.report(&RULE, stmt.range(), message);
                    break;
                }
            }
        }
        _ => {}
    }
}

fn none_test(expr: &Expr) -> Option<(&str, CmpOp)> {
    let cmp = expr.as_compare_expr()?;
    let [Expr::Name(n), Expr::NoneLiteral(_)] = cmp.operands.as_ref() else {
        return None;
    };
    Some((&n.id, *cmp.ops.first()?))
}

fn fallback<'a>(expr: &'a Expr, name: &str) -> Option<&'a Expr> {
    let (primary, other) = match expr {
        Expr::BoolOp(op) if op.op == BoolOp::Or => {
            let [left, right] = op.values.as_slice() else {
                return None;
            };
            (left, right)
        }
        Expr::If(i) => {
            let (tested, op) = none_test(&i.test)?;
            if tested != name {
                return None;
            }
            match op {
                CmpOp::IsNot => (i.body.as_ref(), i.orelse.as_ref()),
                CmpOp::Is => (i.orelse.as_ref(), i.body.as_ref()),
                _ => return None,
            }
        }
        _ => return None,
    };
    (primary.as_name_expr()?.id == name).then_some(other)
}

fn alias(checker: &Checker<'_>, params: &Parameters, name: &str, value: &Expr) -> Option<String> {
    params.find(name)?;
    if let Expr::Name(other) = value {
        params.find(&other.id)?;
        return (other.id != name)
            .then(|| PARAMETER.replace("$P1", name).replace("$P2", &other.id));
    }
    let (kw, key, Some(_)) = pop(value)? else {
        return None;
    };
    let kw = kw.as_name_expr()?;
    (params.kwarg.as_ref()?.name.as_str() == kw.id).then(|| {
        KEYWORD
            .replace("$KW", &kw.id)
            .replace("$KEY", checker.slice(key))
    })
}

fn pop(expr: &Expr) -> Option<(&Expr, &Expr, Option<&Expr>)> {
    let call = expr.as_call_expr()?;
    let attr = call.func.as_attribute_expr()?;
    let (key, rest) = call.arguments.args.split_first()?;
    if attr.attr.as_str() != "pop"
        || !call.arguments.keywords.is_empty()
        || rest.len() > 1
        || key
            .as_string_literal_expr()?
            .value
            .is_implicit_concatenated()
        || rest.first().is_some_and(Expr::is_starred_expr)
    {
        return None;
    }
    Some((&attr.value, key, rest.first()))
}

fn chain(checker: &mut Checker<'_>, expr: &Expr, first: &Expr, second: &Expr) {
    let Some((kw, key, Some(Expr::NoneLiteral(none)))) = pop(first) else {
        return;
    };
    let Some((other, old, default)) = pop(second) else {
        return;
    };
    if ComparableExpr::from(kw) != ComparableExpr::from(other)
        || ComparableExpr::from(key) == ComparableExpr::from(old)
    {
        return;
    }
    let message = CHAIN
        .replace("$KW", checker.slice(kw))
        .replace("$K1", checker.slice(key))
        .replace("$K2", checker.slice(old));
    let fix = if checker.indexer().comment_ranges().intersects(expr.range())
        || matches!(default, Some(Expr::Yield(_) | Expr::YieldFrom(_)))
    {
        None
    } else {
        let mut replacement = checker.slice(first).to_owned();
        if let Some(default) = default {
            let start = usize::from(none.start() - first.start());
            let end = usize::from(none.end() - first.start());
            replacement.replace_range(start..end, &super::render(checker, default));
        }
        if first.start() != expr.start() && replacement.contains(['\n', '\r']) {
            replacement = format!("({replacement})");
        }
        Some(Fix::unsafe_edit(Edit::range_replacement(
            replacement,
            expr.range(),
        )))
    };
    checker.report_full(&RULE, RULE.severity, expr.range(), message, fix);
}
