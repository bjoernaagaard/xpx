use ruff_python_ast::helpers::any_over_stmt;
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::fippy::{
    ExplainerAssignment, assigned_explainer_call, preceding_statements_in_scope, restriction_value,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "fippy/loco-missing-set-y-train",
    name: "loco-missing-set-y-train",
    pack: Pack::Fippy,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Require explainer.set_y_train(y_train) before loco() or restriction='refit'.",
};

const MESSAGE: &str = "fippy LOCO and restriction='refit' read self._y_train and raise AttributeError unless explainer.set_y_train(y_train) was called first. Call explainer.set_y_train(y_train) before loco() or refit().";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, method: &str, receiver: &'a Expr) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    if method != "loco" && restriction_value(call) != Some("refit") {
        return;
    }
    let Expr::Name(receiver_name) = receiver else {
        return;
    };
    let name = receiver_name.id.as_str();

    let mut has_y_train: Option<bool> = None;
    for stmt in preceding_statements_in_scope(checker) {
        match assigned_explainer_call(checker, stmt, name) {
            ExplainerAssignment::Explainer(_) => has_y_train = Some(false),
            ExplainerAssignment::Other => has_y_train = None,
            ExplainerAssignment::Unchanged => {
                if has_y_train == Some(false) && stmt_calls_set_y_train(stmt, name) {
                    has_y_train = Some(true);
                }
            }
        }
    }

    if has_y_train == Some(false) {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}

fn stmt_calls_set_y_train(stmt: &Stmt, receiver_name: &str) -> bool {
    any_over_stmt(stmt, |expr| {
        matches!(
            expr,
            Expr::Call(call)
                if matches!(
                    call.func.as_ref(),
                    Expr::Attribute(attr)
                        if attr.attr.as_str() == "set_y_train"
                            && matches!(attr.value.as_ref(), Expr::Name(n) if n.id.as_str() == receiver_name)
                )
        )
    })
}
