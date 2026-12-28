pub mod deprecated_nuts_sampler_kwargs;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[&deprecated_nuts_sampler_kwargs::RULE];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[(
    "pymc/deprecated-nuts-sampler-kwargs",
    FixSafety::Unsafe,
    "Passing external NUTS sampler backend options via `nuts=` requires PyMC 6.4+ and breaks PyMC 5.x, so the rename from `nuts_sampler_kwargs=` is marked unsafe.",
)];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if pymc_root_member(checker, &call.func) == Some("sample") {
        deprecated_nuts_sampler_kwargs::check(checker, call);
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

pub(crate) fn pymc_root_member<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "pymc") {
        return None;
    }
    let qname = checker.semantic().resolve_qualified_name(expr)?;
    match qname.segments() {
        ["pymc", member] => Some(*member),
        _ => None,
    }
}
