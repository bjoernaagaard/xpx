pub mod constraint_unit_mismatch;
mod dense_identity_quad_form;
mod implicit_reshape_order;
mod mutate_problem_constraints;
pub mod non_dcp_problem;
mod solve_result_as_status;
mod star_matmul;
pub mod unchecked_solver_status;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};
use ruff_python_semantic::{BindingKind, ScopeKind};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &constraint_unit_mismatch::RULE,
    &dense_identity_quad_form::RULE,
    &implicit_reshape_order::RULE,
    &mutate_problem_constraints::RULE,
    &non_dcp_problem::RULE,
    &solve_result_as_status::RULE,
    &star_matmul::RULE,
    &unchecked_solver_status::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[(
    "cvxpy/implicit-reshape-order",
    FixSafety::Mixed,
    "Explicit order requires CVXPY 1.6. The fix stays unsafe without a declared floor.",
)];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if checker.is_rule_enabled(&mutate_problem_constraints::RULE) {
        mutate_problem_constraints::check(checker, stmt);
    }
    unchecked_solver_status::check_stmt(checker, stmt);
}

#[inline]
pub fn check_expr<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    if let Expr::BinOp(product) = expr
        && product.op == ruff_python_ast::Operator::Mult
        && checker.is_rule_enabled(&star_matmul::RULE)
    {
        star_matmul::check(checker, product);
    }
}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if checker.is_rule_enabled(&dense_identity_quad_form::RULE) && call.arguments.len() == 2 {
        dense_identity_quad_form::check(checker, call);
    }
    if checker.is_rule_enabled(&implicit_reshape_order::RULE) {
        implicit_reshape_order::check(checker, call);
    }
    if is_cvxpy_symbol(checker, &call.func, "Problem") {
        constraint_unit_mismatch::check_problem_call(checker, call);
    } else if let Expr::Attribute(attr) = call.func.as_ref()
        && attr.attr.as_str() == "solve"
    {
        non_dcp_problem::check_solve_call(checker, call);
        if checker.is_rule_enabled(&solve_result_as_status::RULE) {
            solve_result_as_status::check(checker, call, &attr.value);
        }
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

/// Resolve inline constructors or a single earlier assignment in this scope.
/// Do not reinterpret a constructor's imports in a different lexical scope.
fn constructor<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a ExprCall> {
    use ruff_text_size::Ranged;
    if let Expr::Call(call) = expr {
        return Some(call);
    }
    let semantic = checker.semantic();
    let binding = semantic.binding(semantic.only_binding(expr.as_name_expr()?)?);
    if binding.scope != semantic.scope_id || binding.statement(semantic)?.end() > expr.start() {
        return None;
    }
    let rhs = unique_local_rhs(checker, expr)?;
    rhs.as_call_expr()
}

fn leaf<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<(&'a str, &'a ExprCall)> {
    let call = constructor(checker, expr)?;
    if !checker.resolves_unambiguously_to_module(&call.func, "cvxpy") {
        return None;
    }
    let path = checker.semantic().resolve_qualified_name(&call.func)?;
    let name = match path.segments() {
        ["cvxpy", name @ ("Variable" | "Constant" | "Parameter")]
        | ["cvxpy", "expressions", "variable", name @ "Variable"]
        | [
            "cvxpy",
            "expressions",
            "constants",
            name @ ("Parameter" | "Constant"),
        ]
        | [
            "cvxpy",
            "expressions",
            "constants",
            "parameter",
            name @ "Parameter",
        ]
        | [
            "cvxpy",
            "expressions",
            "constants",
            "constant",
            name @ "Constant",
        ] => *name,
        _ => return None,
    };
    Some((name, call))
}

/// The dimension rules only use shapes defined in the same statement suite.
fn local_leaf<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<(&'a str, &'a ExprCall)> {
    if let Expr::Name(name) = expr {
        let semantic = checker.semantic();
        let assignment = semantic
            .binding(semantic.only_binding(name)?)
            .statement(semantic)?;
        let suite = crate::rules::pandas::enclosing_suite(
            checker,
            semantic.current_statement(),
            semantic.current_statement_id()?,
        )?;
        ruff_python_ast::traversal::EnclosingSuite::new(&suite, assignment.into())?;
    }
    leaf(checker, expr)
}

fn dimension(expr: &Expr) -> Option<u64> {
    let ruff_python_ast::Number::Int(value) = &expr.as_number_literal_expr()?.value else {
        return None;
    };
    value.as_u64().filter(|&n| n > 0)
}

fn is_problem<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    let Some(call) = constructor(checker, expr) else {
        return false;
    };
    checker.resolves_unambiguously_to_module(&call.func, "cvxpy")
        && checker
            .semantic()
            .resolve_qualified_name(&call.func)
            .is_some_and(|q| {
                matches!(
                    q.segments(),
                    ["cvxpy", "Problem"] | ["cvxpy", "problems", "problem", "Problem"]
                )
            })
}
