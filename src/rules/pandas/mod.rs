pub mod apply_pd_series;

use ruff_python_ast::{Expr, ExprCall};

use crate::checker::Checker;

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if let Expr::Attribute(attr) = call.func.as_ref()
        && attr.attr.as_str() == "apply"
    {
        apply_pd_series::check(checker, call);
    }
}
