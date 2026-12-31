pub mod undelayed_parallel_call;

use ruff_python_ast::{Expr, ExprCall};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};
use crate::rules::unique_eager_binding;

pub const RULES: &[&RuleMeta] = &[&undelayed_parallel_call::RULE];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    undelayed_parallel_call::check(checker, call);
}

fn joblib_member(checker: &Checker<'_>, expr: &Expr, name: &str) -> bool {
    if unique_eager_binding(checker, expr, None).is_none()
        || !checker.resolves_unambiguously_to_module(expr, "joblib")
    {
        return false;
    }
    checker
        .semantic()
        .resolve_qualified_name(expr)
        .is_some_and(|qname| {
            matches!(
                qname.segments(),
                ["joblib", member] | ["joblib", "parallel", member] if *member == name
            )
        })
}
