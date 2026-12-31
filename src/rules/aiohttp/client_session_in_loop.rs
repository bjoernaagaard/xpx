use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::{
    BoolOp, CmpOp, Comprehension, Expr, ExprCall, ExprName, Keyword, Stmt, UnaryOp,
};
use ruff_python_semantic::BindingKind;
use ruff_text_size::{Ranged, TextRange};

use super::is_client_session;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{
    in_raises_context, is_pure_literal, is_repeatable_receiver, lists_every_argument,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "aiohttp/client-session-in-loop",
    name: "client-session-in-loop",
    pack: Pack::Aiohttp,
    severity: Severity::Info,
    fix_safety: FixSafety::None,
    summary: "Share a client session across repeated requests.",
};

const MESSAGE: &str = "This creates a new client session inside a loop. If it runs repeatedly and the requests can share cookies and connections, create one session outside the loop and reuse it.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let sem = checker.semantic();
    if !checker.is_rule_enabled(&RULE)
        || !checker.in_loop()
        || sem.in_annotation()
        || sem.in_type_alias_value()
        || sem.in_deferred_type_alias_value()
        || !is_client_session(checker, &call.func)
        || in_raises_context(checker)
    {
        return;
    }

    let loop_span = active_loop_span(checker, call.range());
    if is_lazy_init_guard(checker, call, loop_span)
        || has_non_hoistable_arguments(checker, call, loop_span)
    {
        return;
    }

    checker.report(&RULE, call.range(), MESSAGE);
}

#[derive(Clone, Copy)]
struct LoopSpan {
    outer: TextRange,
    excluded_init: Option<TextRange>,
    excluded_else: Option<TextRange>,
}

impl LoopSpan {
    fn contains_per_iteration(self, range: TextRange) -> bool {
        self.outer.contains_range(range)
            && self.excluded_init.is_none_or(|r| !r.contains_range(range))
            && self.excluded_else.is_none_or(|r| !r.contains_range(range))
    }
}

fn is_lazy_init_guard(checker: &Checker<'_>, call: &ExprCall, loop_span: Option<LoopSpan>) -> bool {
    let sem = checker.semantic();
    if sem.current_expression_parent().is_some() {
        return false;
    }
    let target = match sem.current_statement() {
        Stmt::Assign(assign) if let [target] = assign.targets.as_slice() => target,
        Stmt::AnnAssign(ann) if ann.value.is_some() => ann.target.as_ref(),
        _ => return false,
    };

    let mut has_guard = false;
    for stmt in sem.current_statements().skip(1) {
        match stmt {
            Stmt::For(_) | Stmt::While(_) | Stmt::FunctionDef(_) | Stmt::ClassDef(_) => break,
            Stmt::If(if_stmt) => {
                if body_range(&if_stmt.body).is_some_and(|r| r.contains_range(call.range())) {
                    if guards_lazy_target(&if_stmt.test, target) {
                        has_guard = true;
                        break;
                    }
                    continue;
                }
                for clause in &if_stmt.elif_else_clauses {
                    if !body_range(&clause.body).is_some_and(|r| r.contains_range(call.range())) {
                        continue;
                    }
                    let guarded = match &clause.test {
                        Some(test) => guards_lazy_target(test, target),
                        None => {
                            if_stmt.elif_else_clauses.len() == 1
                                && guards_existing_target(&if_stmt.test, target)
                        }
                    };
                    if guarded {
                        has_guard = true;
                        break;
                    }
                }
                if has_guard {
                    break;
                }
            }
            _ => {}
        }
    }
    has_guard && is_lazy_target_persistable(checker, target, loop_span)
}

fn is_lazy_target_persistable(
    checker: &Checker<'_>,
    target: &Expr,
    loop_span: Option<LoopSpan>,
) -> bool {
    const MAX_BINDINGS: usize = 64;
    match target {
        Expr::Name(name) => {
            let Some(span) = loop_span else {
                return false;
            };
            let sem = checker.semantic();
            let scope = sem.current_scope();
            let mut has_outer_binding = false;
            for (count, bid) in scope.get_all(&name.id).enumerate() {
                if count >= MAX_BINDINGS {
                    return false;
                }
                let binding = sem.binding(bid);
                if matches!(binding.kind, BindingKind::Annotation) {
                    continue;
                }
                if binding.range() == target.range() {
                    continue;
                }
                if matches!(
                    binding.kind,
                    BindingKind::Global(_) | BindingKind::Nonlocal(_, _)
                ) {
                    has_outer_binding = true;
                    continue;
                }
                if span.contains_per_iteration(binding.range()) {
                    return false;
                }
                if binding.start() < span.outer.start() {
                    has_outer_binding = true;
                }
            }
            has_outer_binding
        }
        Expr::Attribute(_) => is_repeatable_receiver(target),
        _ => false,
    }
}

fn guards_lazy_target(test: &Expr, target: &Expr) -> bool {
    match test {
        Expr::Compare(cmp) => {
            matches!(&*cmp.ops, [CmpOp::Is | CmpOp::Eq])
                && matches!(&*cmp.operands, [left, right] if matches_target_and_none(left, right, target))
        }
        Expr::UnaryOp(unary) if unary.op == UnaryOp::Not => {
            ComparableExpr::from(unary.operand.as_ref()) == ComparableExpr::from(target)
        }
        Expr::BoolOp(bool_op) => match bool_op.op {
            BoolOp::And => bool_op
                .values
                .iter()
                .any(|value| guards_lazy_target(value, target)),
            BoolOp::Or => {
                let mut has_lazy = false;
                for value in &bool_op.values {
                    if guards_lazy_target(value, target) {
                        has_lazy = true;
                    } else if !is_closed_attr(value, target) {
                        return false;
                    }
                }
                has_lazy
            }
        },
        _ => false,
    }
}

fn is_closed_attr(expr: &Expr, target: &Expr) -> bool {
    expr.as_attribute_expr().is_some_and(|attr| {
        attr.attr.as_str() == "closed"
            && ComparableExpr::from(attr.value.as_ref()) == ComparableExpr::from(target)
    })
}

fn guards_existing_target(test: &Expr, target: &Expr) -> bool {
    match test {
        Expr::Compare(cmp) => {
            matches!(&*cmp.ops, [CmpOp::IsNot | CmpOp::NotEq])
                && matches!(&*cmp.operands, [left, right] if matches_target_and_none(left, right, target))
        }
        _ => ComparableExpr::from(test) == ComparableExpr::from(target),
    }
}

fn matches_target_and_none(left: &Expr, right: &Expr, target: &Expr) -> bool {
    (left.is_none_literal_expr() && ComparableExpr::from(right) == ComparableExpr::from(target))
        || (right.is_none_literal_expr()
            && ComparableExpr::from(left) == ComparableExpr::from(target))
}

fn has_non_hoistable_arguments(
    checker: &Checker<'_>,
    call: &ExprCall,
    loop_span: Option<LoopSpan>,
) -> bool {
    if call.arguments.is_empty() {
        return false;
    }
    if !lists_every_argument(&call.arguments) || call.arguments.args.len() > 1 {
        return true;
    }

    if let Some(base_url) = call.arguments.args.first()
        && !is_hoistable_immutable_arg(checker, base_url, loop_span)
    {
        return true;
    }

    call.arguments
        .keywords
        .iter()
        .any(|kw| !is_hoistable_keyword(checker, kw, loop_span))
}

fn is_hoistable_keyword(
    checker: &Checker<'_>,
    keyword: &Keyword,
    loop_span: Option<LoopSpan>,
) -> bool {
    let Some(arg) = keyword.arg.as_deref() else {
        return false;
    };
    match arg {
        "connector_owner" => false,
        "connector" | "proxy" | "proxy_auth" | "auth" | "cookies" | "cookie_jar" => {
            keyword.value.is_none_literal_expr()
        }
        name if is_immutable_config_keyword(name) => {
            is_hoistable_immutable_arg(checker, &keyword.value, loop_span)
        }
        _ => is_literal_config_value(&keyword.value),
    }
}

fn is_immutable_config_keyword(name: &str) -> bool {
    matches!(
        name,
        "base_url"
            | "timeout"
            | "read_timeout"
            | "conn_timeout"
            | "ssl_shutdown_timeout"
            | "raise_for_status"
            | "auto_decompress"
            | "trust_env"
            | "requote_redirect_url"
            | "read_bufsize"
            | "max_line_size"
            | "max_field_size"
            | "max_headers"
            | "version"
    )
}

fn is_hoistable_immutable_arg(
    checker: &Checker<'_>,
    expr: &Expr,
    loop_span: Option<LoopSpan>,
) -> bool {
    if is_literal_config_value(expr) {
        return true;
    }
    let Expr::Name(name) = expr else {
        return false;
    };
    let Some(span) = loop_span else {
        return false;
    };
    is_outer_single_binding(checker, name, span)
}

fn is_literal_config_value(expr: &Expr) -> bool {
    match expr {
        Expr::UnaryOp(unary)
            if matches!(unary.op, UnaryOp::UAdd | UnaryOp::USub | UnaryOp::Not) =>
        {
            is_literal_config_value(&unary.operand)
        }
        _ => is_pure_literal(expr),
    }
}

fn is_outer_single_binding(checker: &Checker<'_>, name: &ExprName, loop_span: LoopSpan) -> bool {
    let semantic = checker.semantic();
    let Some(bid) = semantic.resolve_name(name) else {
        return false;
    };
    let binding = semantic.binding(bid);
    if matches!(
        binding.kind,
        BindingKind::Global(_)
            | BindingKind::Nonlocal(_, _)
            | BindingKind::Deletion
            | BindingKind::UnboundException(_)
    ) {
        return false;
    }
    let id = name.id.as_str();
    let scope = &semantic.scopes[binding.scope];
    if scope.get(id) != Some(bid)
        || scope.shadowed_binding(bid).is_some()
        || semantic.rebinding_scopes(bid).is_some()
        || checker.externally_rebound(binding.scope, id)
        || scope.uses_star_imports()
        || checker.is_shadowed_by_active_type_param(id, Some(binding.scope))
    {
        return false;
    }
    if binding.scope != semantic.scope_id && semantic.current_scope().has(id) {
        return false;
    }
    !loop_span.contains_per_iteration(binding.range())
}

fn active_loop_span(checker: &Checker<'_>, call_range: TextRange) -> Option<LoopSpan> {
    let semantic = checker.semantic();
    for expr in semantic.current_expressions() {
        let generators: &[Comprehension] = match expr {
            Expr::Lambda(lambda) if lambda.body.range().contains_range(call_range) => break,
            Expr::ListComp(comp) => &comp.generators,
            Expr::SetComp(comp) => &comp.generators,
            Expr::DictComp(comp) => &comp.generators,
            Expr::Generator(comp) => &comp.generators,
            _ => continue,
        };
        let first_iter = generators.first().map(|g| g.iter.range());
        if first_iter.is_some_and(|iter_range| iter_range.contains_range(call_range)) {
            continue;
        }
        return Some(LoopSpan {
            outer: expr.range(),
            excluded_init: first_iter,
            excluded_else: None,
        });
    }

    for stmt in semantic.current_statements() {
        match stmt {
            Stmt::FunctionDef(func)
                if body_range(&func.body).is_some_and(|r| r.contains_range(call_range)) =>
            {
                break;
            }
            Stmt::ClassDef(cls)
                if body_range(&cls.body).is_some_and(|r| r.contains_range(call_range)) =>
            {
                break;
            }
            Stmt::For(for_stmt)
                if body_range(&for_stmt.body).is_some_and(|r| r.contains_range(call_range)) =>
            {
                return Some(LoopSpan {
                    outer: for_stmt.range(),
                    excluded_init: Some(for_stmt.iter.range()),
                    excluded_else: body_range(&for_stmt.orelse),
                });
            }
            Stmt::While(while_stmt)
                if while_stmt.test.range().contains_range(call_range)
                    || body_range(&while_stmt.body)
                        .is_some_and(|r| r.contains_range(call_range)) =>
            {
                return Some(LoopSpan {
                    outer: while_stmt.range(),
                    excluded_init: None,
                    excluded_else: body_range(&while_stmt.orelse),
                });
            }
            _ => {}
        }
    }
    None
}

fn body_range(body: &[Stmt]) -> Option<TextRange> {
    Some(TextRange::new(body.first()?.start(), body.last()?.end()))
}
