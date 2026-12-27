pub mod arch;
pub mod pandas;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::Pack;

pub fn check_module(_checker: &mut Checker<'_>, _module: &ModModule) {}

pub fn check_stmt(_checker: &mut Checker<'_>, _stmt: &Stmt) {}

pub fn check_expr(_checker: &mut Checker<'_>, _expr: &Expr) {}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if checker.is_pack_active(Pack::Arch) {
        arch::check_call(checker, call);
    }
    if checker.is_pack_active(Pack::Pandas) {
        pandas::check_call(checker, call);
    }
}

pub fn check_attribute(_checker: &mut Checker<'_>, _attr: &ExprAttribute) {}
