mod rolling_crosses_groups;
mod rolling_includes_current;
mod target_encoder_before_outer_cv;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

use crate::rules::{
    cvxpy::unique_local_rhs,
    pandas::{lists_every_argument, method_call},
};
use ruff_python_semantic::{Binding, BindingKind, ScopeKind};
use ruff_text_size::Ranged;

pub const RULES: &[&RuleMeta] = &[
    &rolling_crosses_groups::RULE,
    &rolling_includes_current::RULE,
    &target_encoder_before_outer_cv::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

// Both workflows require earlier, unambiguous definitions in the consumer's scope.
pub(super) fn local_binding<'a, 'b>(
    checker: &'b Checker<'a>,
    expr: &Expr,
) -> Option<&'b Binding<'a>> {
    let sem = checker.semantic();
    let name = expr.as_name_expr()?;
    let id = sem.only_binding(name)?;
    let binding = sem.binding(id);
    (binding.scope == sem.scope_id
        && sem.current_scope().get(&name.id) == Some(id)
        && sem.rebinding_scopes(id).is_none()
        && binding.end() < expr.start()
        && !sem.current_scope().kind.is_class())
    .then_some(binding)
}

pub(super) fn fresh_value<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a Expr> {
    if expr.is_call_expr() {
        return Some(expr);
    }
    let binding = local_binding(checker, expr)?;
    if binding
        .references()
        .any(|id| checker.semantic().reference(id).start() < expr.start())
        || !matches!(
            checker.semantic().parent_statement(binding.source?),
            None | Some(Stmt::FunctionDef(_))
        )
    {
        return None;
    }
    unique_local_rhs(checker, expr).filter(|rhs| rhs.end() < expr.start())
}

pub(super) fn resolved(checker: &Checker<'_>, func: &Expr, path: &[&str]) -> bool {
    let sem = checker.semantic();
    if !sem.matches_qualified_name(func, path)
        || !path
            .first()
            .is_some_and(|root| checker.resolves_unambiguously_to_module(func, root))
    {
        return false;
    }
    let Some(id) = crate::checker::expr_head_name(func).and_then(|n| sem.only_binding(n)) else {
        return false;
    };
    // Imports can be patched without rebinding the imported name.
    !sem.binding(id).references().any(|id| {
        let reference = sem.reference(id);
        if reference.start() >= func.start() {
            return false;
        }
        let Some(node) = reference.expression_id() else {
            return true;
        };
        let mut chain = sem.expressions(node).skip(1);
        match chain.next() {
            Some(Expr::Attribute(attr)) => {
                attr.ctx != ruff_python_ast::ExprContext::Load
                    || chain
                        .map_while(Expr::as_attribute_expr)
                        .any(|a| a.ctx != ruff_python_ast::ExprContext::Load)
            }
            Some(Expr::Call(call)) => call.func.range() != reference.range(),
            _ => true,
        }
    })
}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !lists_every_argument(&call.arguments) {
        return;
    }
    if checker.is_rule_enabled(&target_encoder_before_outer_cv::RULE) {
        target_encoder_before_outer_cv::check(checker, call);
    }
    let Some(method) = call.func.as_attribute_expr() else {
        return;
    };
    if method.attr.as_str() != "rolling"
        || !(checker.is_rule_enabled(&rolling_crosses_groups::RULE)
            || checker.is_rule_enabled(&rolling_includes_current::RULE))
    {
        return;
    }
    let Some((panel, prior)) = declaration(checker, &method.value) else {
        return;
    };
    if panel && checker.is_rule_enabled(&rolling_crosses_groups::RULE) {
        rolling_crosses_groups::check(checker, call);
    }
    if prior && checker.is_rule_enabled(&rolling_includes_current::RULE) {
        rolling_includes_current::check(checker, call, &method.value);
    }
}

fn declaration(checker: &Checker<'_>, receiver: &Expr) -> Option<(bool, bool)> {
    let workflow = checker.config().workflow.as_ref()?;
    let sem = checker.semantic();
    let source = if let Some((method, args)) = method_call(receiver) {
        if method.attr.as_str() != "shift" || !lists_every_argument(args) || args.len() > 1 {
            return None;
        }
        &*method.value
    } else {
        receiver
    };
    if let ScopeKind::Lambda(lambda) = sem.current_scope().kind {
        let mut parents = sem
            .current_expressions()
            .skip_while(|e| e.range() != lambda.range());
        let (outer, args) = method_call(parents.nth(1)?)?;
        let ScopeKind::Function(function) = sem.current_scopes().nth(1)?.kind else {
            return None;
        };
        let sub = outer.value.as_subscript_expr()?;
        let (group, keys) = method_call(&sub.value)?;
        let frame = sem.binding(sem.only_binding(group.value.as_name_expr()?)?);
        if !matches!(outer.attr.as_str(), "transform" | "apply")
            || args.len() != 1
            || group.attr.as_str() != "groupby"
            || !lists_every_argument(keys)
            || !matches!(frame.kind, BindingKind::Argument)
            || frame.references().count() != 1
            || !crate::rules::pandas::is_name(
                source,
                crate::rules::pandas::single_parameter(lambda)?,
            )
        {
            return None;
        }
        let column = sub.slice.as_string_literal_expr()?.value.to_str();
        let (_, prior) = workflow.rolling(checker.path(), &function.name, column)?;
        return Some((false, prior));
    }
    let ScopeKind::Function(function) = sem.current_scope().kind else {
        return None;
    };
    let (frame, column) = if let Expr::Subscript(sub) = source {
        (
            &*sub.value,
            sub.slice.as_string_literal_expr()?.value.to_str(),
        )
    } else {
        (source, source.as_name_expr()?.id.as_str())
    };
    let binding = local_binding(checker, frame)?;
    if !matches!(binding.kind, BindingKind::Argument)
        || binding
            .references()
            .any(|id| sem.reference(id).start() < frame.start())
    {
        return None;
    }
    workflow.rolling(checker.path(), &function.name, column)
}
