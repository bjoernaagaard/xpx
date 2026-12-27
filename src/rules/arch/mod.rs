pub mod reindex_is_default;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[&reindex_is_default::RULE];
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

const MODEL_CONSTRUCTORS: &[&str] = &[
    "arch_model",
    "ARCHInMean",
    "ARX",
    "ConstantMean",
    "HARX",
    "LS",
    "MAMean",
    "ZeroMean",
];

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if let Expr::Attribute(attr) = call.func.as_ref()
        && attr.attr.as_str() == "forecast"
    {
        reindex_is_default::check(checker, call);
    }
}

/// Returns `true` if `expr` originates from an `arch` model constructor or `.fit(...)`/`.fix(...)`
/// result.
pub(crate) fn is_arch_model_or_result<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    is_arch_model_or_result_depth(checker, expr, 0)
}

fn is_arch_model_or_result_depth<'a>(checker: &Checker<'a>, expr: &'a Expr, depth: u8) -> bool {
    if depth >= 4 {
        return false;
    }
    match expr {
        Expr::Call(call) => {
            if is_arch_model_constructor(checker, call) {
                return true;
            }
            if let Expr::Attribute(attr) = call.func.as_ref()
                && matches!(attr.attr.as_str(), "fit" | "fix")
            {
                return is_arch_model_or_result_depth(checker, &attr.value, depth + 1);
            }
            false
        }
        Expr::Name(name) => {
            if checker.has_non_assign_binding_in_module(name.id.as_str()) {
                return false;
            }
            checker.all_assignments_match(expr, |rhs| {
                is_arch_model_or_result_depth(checker, rhs, depth + 1)
            })
        }
        _ => false,
    }
}

fn is_arch_model_constructor(checker: &Checker<'_>, call: &ExprCall) -> bool {
    if !checker.resolves_unambiguously_to_module(&call.func, "arch") {
        return false;
    }
    let Some(qname) = checker.semantic().resolve_qualified_name(&call.func) else {
        return false;
    };
    let segments = qname.segments();
    segments.first() == Some(&"arch")
        && segments
            .last()
            .is_some_and(|name| MODEL_CONSTRUCTORS.contains(name))
}
