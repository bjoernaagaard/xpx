pub mod apply_axis_0_unsupported;

use ruff_python_ast::{Expr, ExprCall};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[&apply_axis_0_unsupported::RULE];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if let Expr::Attribute(method) = &*call.func
        && method.attr.as_str() == "apply"
        && checker.is_rule_enabled(&apply_axis_0_unsupported::RULE)
    {
        apply_axis_0_unsupported::check(checker, call, &method.value);
    }
}
