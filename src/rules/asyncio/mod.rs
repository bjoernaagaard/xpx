pub mod run_in_async;
pub mod unawaited_gather;

use ruff_python_ast::{Expr, ExprCall};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[&run_in_async::RULE, &unawaited_gather::RULE];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

pub fn check_call(checker: &mut Checker<'_>, call: &ExprCall) {
    match call.func.as_ref() {
        Expr::Attribute(attr) => match attr.attr.as_str() {
            "run" => run_in_async::check(checker, call),
            "gather" => unawaited_gather::check(checker, call),
            _ => {}
        },
        Expr::Name(_) => {
            run_in_async::check(checker, call);
            unawaited_gather::check(checker, call);
        }
        _ => {}
    }
}
