pub mod constraint_unit_mismatch;
pub mod non_dcp_problem;
pub mod unchecked_solver_status;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};
use ruff_python_semantic::{BindingKind, ScopeKind};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &constraint_unit_mismatch::RULE,
    &non_dcp_problem::RULE,
    &unchecked_solver_status::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    unchecked_solver_status::check_stmt(checker, stmt);
}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if is_cvxpy_symbol(checker, &call.func, "Problem") {
        constraint_unit_mismatch::check_problem_call(checker, call);
    } else if let Expr::Attribute(attr) = call.func.as_ref()
        && attr.attr.as_str() == "solve"
    {
        non_dcp_problem::check_solve_call(checker, call);
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

/// Returns `true` if `expr` resolves unambiguously to `cvxpy...<symbol>`.
pub(crate) fn is_cvxpy_symbol(checker: &Checker<'_>, expr: &Expr, symbol: &str) -> bool {
    if !checker.resolves_unambiguously_to_module(expr, "cvxpy") {
        return false;
    }
    let Some(qname) = checker.semantic().resolve_qualified_name(expr) else {
        return false;
    };
    let segments = qname.segments();
    segments.first() == Some(&"cvxpy") && segments.last() == Some(&symbol)
}

/// Resolve a bare local `Name` to its unique assignment RHS expression in its owning scope.
pub(crate) fn unique_local_rhs<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a Expr> {
    let Expr::Name(name) = expr else {
        return None;
    };
    let s = name.id.as_str();
    let active_scope = checker.semantic().scope_id;
    let binding_id = checker
        .semantic()
        .scopes
        .ancestor_ids(active_scope)
        .find_map(|sid| {
            let scope = &checker.semantic().scopes[sid];
            match scope.kind {
                ScopeKind::Generator { .. } | ScopeKind::Function(_) | ScopeKind::Lambda(_) => {
                    scope.get(s)
                }
                _ => None,
            }
        })
        .or_else(|| checker.semantic().resolve_name(name))?;

    let owning_scope = checker.semantic().binding(binding_id).scope;
    let mut rhs_found: Option<&'a Expr> = None;

    for bid in checker.semantic().scopes[owning_scope].get_all(s) {
        if checker.semantic().rebinding_scopes(bid).is_some() {
            return None;
        }
        let binding = checker.semantic().binding(bid);
        match &binding.kind {
            BindingKind::Annotation => {}
            BindingKind::Assignment => {
                if rhs_found.is_some() {
                    return None;
                }
                let stmt = binding.statement(checker.semantic())?;
                let rhs = match stmt {
                    Stmt::Assign(assign)
                        if assign.targets.len() == 1
                            && matches!(assign.targets[0], Expr::Name(ref t) if t.id == name.id) =>
                    {
                        assign.value.as_ref()
                    }
                    Stmt::AnnAssign(ann) if matches!(ann.target.as_ref(), Expr::Name(t) if t.id == name.id) => {
                        ann.value.as_deref()?
                    }
                    _ => return None,
                };
                rhs_found = Some(rhs);
            }
            _ => return None,
        }
    }

    rhs_found
}
