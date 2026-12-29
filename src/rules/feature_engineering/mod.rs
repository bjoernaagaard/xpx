mod rolling_crosses_groups;
mod rolling_includes_current;
mod target_encoder_before_outer_cv;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ExprContext, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

use crate::rules::{
    cvxpy::unique_local_rhs,
    pandas::{lists_every_argument, method_call},
};
use ruff_python_semantic::{Binding, BindingKind, ResolvedReference, ScopeId, ScopeKind};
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
    binding_in(checker, expr, checker.semantic().scope_id)
}

fn binding_in<'a, 'b>(
    checker: &'b Checker<'a>,
    expr: &Expr,
    scope: ScopeId,
) -> Option<&'b Binding<'a>> {
    let sem = checker.semantic();
    let name = expr.as_name_expr()?;
    let id = sem.only_binding(name)?;
    let binding = sem.binding(id);
    (binding.scope == scope
        && sem.scopes[scope].get(&name.id) == Some(id)
        && sem.rebinding_scopes(id).is_none()
        && binding.end() < expr.start()
        && !sem.scopes[scope].kind.is_class())
    .then_some(binding)
}

pub(super) fn fresh_value<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a Expr> {
    if expr.is_call_expr() {
        return Some(expr);
    }
    fresh_binding(checker, expr)?;
    unique_local_rhs(checker, expr).filter(|rhs| rhs.end() < expr.start())
}

// Python evaluates the right-hand side of a plain assignment before any target.
pub(super) fn prior_use(checker: &Checker<'_>, expr: &Expr, reference: &ResolvedReference) -> bool {
    reference.start() < expr.start()
        && !matches!(checker.semantic().current_statement(), Stmt::Assign(a)
            if a.value.range().contains_range(expr.range())
                && a.targets.iter().any(|target| target.range().contains_range(reference.range())))
}

pub(super) fn fresh_binding<'a, 'b>(
    checker: &'b Checker<'a>,
    expr: &Expr,
) -> Option<&'b Binding<'a>> {
    let binding = local_binding(checker, expr)?;
    let sem = checker.semantic();
    let parent = sem.parent_statement(binding.source?);
    (matches!(parent, None | Some(Stmt::FunctionDef(_)))
        && !binding
            .references()
            .any(|id| prior_use(checker, expr, sem.reference(id))))
    .then_some(binding)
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
    !sem.binding(id).references().any(|reference_id| {
        let reference = sem.reference(reference_id);
        // A module-level patch after a function definition may run before its body.
        if reference.start() == func.start()
            || (reference.start() > func.start() && sem.binding(id).scope == sem.scope_id)
        {
            return false;
        }
        let Some(node) = reference.expression_id() else {
            return true;
        };
        let mut chain = sem
            .expressions(node)
            .skip(1)
            .skip_while(|e| matches!(e, Expr::List(_) | Expr::Tuple(_)));
        match chain.next() {
            Some(Expr::Attribute(attr)) => {
                attr.ctx != ExprContext::Load
                    || chain
                        .map_while(Expr::as_attribute_expr)
                        .any(|a| a.ctx != ExprContext::Load)
            }
            Some(Expr::Call(call)) => {
                call.func.range() != reference.range()
                    && !(reference.is_load()
                        && sem.matches_qualified_name(&call.func, super::time_series::EVALUATE))
            }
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
    let Some(window) = declaration(checker, &method.value) else {
        return;
    };
    if window.crosses_groups && checker.is_rule_enabled(&rolling_crosses_groups::RULE) {
        rolling_crosses_groups::check(checker, call);
    }
    if window.prior && checker.is_rule_enabled(&rolling_includes_current::RULE) {
        rolling_includes_current::check(checker, call, &method.value, window.direct_groupby);
    }
}

struct Window {
    crosses_groups: bool,
    prior: bool,
    direct_groupby: bool,
}

fn declaration(checker: &Checker<'_>, receiver: &Expr) -> Option<Window> {
    let workflow = checker.config().workflow.as_ref()?;
    let sem = checker.semantic();
    let source = if let Some((method, args)) = method_call(receiver) {
        if method.attr.as_str() != "shift"
            || !lists_every_argument(args)
            || args.args.len() > 1
            || args.keywords.iter().any(|kw| match kw.arg.as_deref() {
                Some("periods") => !args.args.is_empty(),
                Some("fill_value") => !kw.value.is_literal_expr(),
                _ => true,
            })
        {
            return None;
        }
        &*method.value
    } else {
        receiver
    };
    let (function, input, lambda) = match sem.current_scope().kind {
        ScopeKind::Function(function) => (function, source, false),
        ScopeKind::Lambda(lambda) => {
            let outer = sem
                .current_expressions()
                .skip_while(|e| e.range() != lambda.range())
                .nth(1)?;
            let (method, args) = method_call(outer)?;
            let ScopeKind::Function(function) = sem.current_scopes().nth(1)?.kind else {
                return None;
            };
            if !matches!(method.attr.as_str(), "transform" | "apply")
                || args.len() != 1
                || crate::rules::pandas::single_parameter(lambda).is_none()
                || !matches!(local_binding(checker, source)?.kind, BindingKind::Argument)
            {
                return None;
            }
            (function, &*method.value, true)
        }
        _ => return None,
    };
    let (base, column) = match input {
        Expr::Subscript(sub) => (
            &*sub.value,
            sub.slice.as_string_literal_expr()?.value.to_str(),
        ),
        Expr::Name(name) => (input, name.id.as_str()),
        _ => return None,
    };
    let (required, prior) = workflow.rolling(checker.path(), &function.name, column)?;
    let (frame, missing, grouped) = if let Some((method, args)) = method_call(base) {
        if method.attr.as_str() != "groupby" || !lists_every_argument(args) {
            return None;
        }
        let by = args.find_argument_value("by", 0)?;
        let keys = by
            .as_list_expr()
            .map_or_else(|| std::slice::from_ref(by), |l| l.elts.as_slice());
        let keys = keys
            .iter()
            .map(|k| Some(k.as_string_literal_expr()?.value.to_str()))
            .collect::<Option<rustc_hash::FxHashSet<_>>>()?;
        // A shift on GroupBy returns a Series. Inside a transform each group stays isolated.
        let missing = !required.is_empty()
            && ((!lambda && receiver.is_call_expr())
                || keys != required.iter().map(String::as_str).collect());
        (&*method.value, missing, true)
    } else if lambda {
        return None;
    } else {
        (base, !required.is_empty(), false)
    };
    let scope = sem.current_scope_ids().nth(usize::from(lambda))?;
    let binding = binding_in(checker, frame, scope)?;
    if !matches!(binding.kind, BindingKind::Argument)
        || binding
            .references()
            .any(|id| prior_use(checker, frame, sem.reference(id)))
    {
        return None;
    }
    Some(Window {
        crosses_groups: missing,
        prior,
        direct_groupby: grouped && !lambda,
    })
}
