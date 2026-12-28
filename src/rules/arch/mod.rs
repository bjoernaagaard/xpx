pub mod opt_bandwidth_as_bandwidth;
pub mod reindex_is_default;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[&opt_bandwidth_as_bandwidth::RULE, &reindex_is_default::RULE];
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

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Some(callee) = callee(checker, call) else {
        return;
    };
    match callee {
        Callee::Arch(name) => {
            opt_bandwidth_as_bandwidth::check(checker, call, name);
        }
        Callee::Method {
            name: "forecast",
            receiver,
        } => reindex_is_default::check(checker, call, receiver),
        Callee::Method { .. } => {}
    }
}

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

/// What a call calls: something imported from `arch`, or a method of an object of any type.
#[derive(Clone, Copy)]
pub enum Callee<'a> {
    Arch(&'a str),
    Method { name: &'a str, receiver: &'a Expr },
}

pub(crate) fn callee<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> Option<Callee<'a>> {
    if let Some(name) = arch_callable(checker, &call.func) {
        return Some(Callee::Arch(name));
    }
    let Expr::Attribute(func) = call.func.as_ref() else {
        return None;
    };
    Some(Callee::Method {
        name: func.attr.as_str(),
        receiver: &func.value,
    })
}

/// The unqualified name of a class or function that is imported from `arch`.
fn arch_callable<'a>(checker: &Checker<'a>, func: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(func, "arch") {
        return None;
    }
    let qualified_name = checker.semantic().resolve_qualified_name(func)?;
    match qualified_name.segments() {
        ["arch", .., name] => Some(name),
        _ => None,
    }
}

/// Returns `true` if `expr` is a call that satisfies `pred`, or a variable that the file assigns
/// from such calls and binds in no other way.
pub(crate) fn traces_to_call<'a>(
    checker: &Checker<'a>,
    expr: &'a Expr,
    pred: &dyn Fn(&'a ExprCall) -> bool,
) -> bool {
    match expr {
        Expr::Call(call) => pred(call),
        Expr::Name(name) => {
            !checker.has_non_assign_binding_in_module(name.id.as_str())
                && checker.all_assignments_match(
                    expr,
                    |value| matches!(value, Expr::Call(call) if pred(call)),
                )
        }
        _ => false,
    }
}

/// Returns `true` for a model that `arch_model` or a mean class builds.
pub(crate) fn is_arch_model<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    traces_to_call(checker, expr, &|call| {
        arch_callable(checker, &call.func).is_some_and(|name| MODEL_CONSTRUCTORS.contains(&name))
    })
}

/// Returns `true` for the result of `fit` or `fix` on an `arch` model.
pub(crate) fn is_arch_result<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    traces_to_call(checker, expr, &|call| {
        fit_receiver(call).is_some_and(|model| is_arch_model(checker, model))
    })
}

pub(crate) fn is_arch_model_or_result<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    is_arch_model(checker, expr) || is_arch_result(checker, expr)
}

/// The model in `model.fit(...)` or `model.fix(...)`.
pub(crate) fn fit_receiver(call: &ExprCall) -> Option<&Expr> {
    match call.func.as_ref() {
        Expr::Attribute(func) if matches!(func.attr.as_str(), "fit" | "fix") => Some(&func.value),
        _ => None,
    }
}
