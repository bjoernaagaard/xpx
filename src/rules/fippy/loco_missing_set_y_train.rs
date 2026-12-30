use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::fippy::{
    ExplainerAssignment, assigned_explainer_call, receiver_resolves_to_range, restriction_value,
};
use crate::rules::{previous_siblings, suites_in_scope};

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

    let mut has_y_train: Option<(bool, TextRange)> = None;
    let suites = suites_in_scope(checker);
    for stmt in suites.iter().flat_map(previous_siblings) {
        match assigned_explainer_call(checker, stmt, name) {
            ExplainerAssignment::Explainer(_, range) => has_y_train = Some((false, range)),
            ExplainerAssignment::Other => has_y_train = None,
            ExplainerAssignment::Unchanged => {
                if let Some((false, range)) = has_y_train
                    && stmt_calls_set_y_train(stmt, name)
                {
                    has_y_train = Some((true, range));
                }
            }
        }
    }

    if let Some((false, range)) = has_y_train
        && receiver_resolves_to_range(checker, receiver_name, range)
    {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}

struct SetYTrainFinder<'a> {
    receiver_name: &'a str,
    found: bool,
}

impl<'a> Visitor<'a> for SetYTrainFinder<'_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if self.found || matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            return;
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if self.found || matches!(expr, Expr::Lambda(_)) {
            return;
        }
        if let Expr::Call(call) = expr
            && let Expr::Attribute(attr) = call.func.as_ref()
            && attr.attr.as_str() == "set_y_train"
            && matches!(attr.value.as_ref(), Expr::Name(n) if n.id.as_str() == self.receiver_name)
        {
            self.found = true;
            return;
        }
        walk_expr(self, expr);
    }
}

fn stmt_calls_set_y_train(stmt: &Stmt, receiver_name: &str) -> bool {
    let mut finder = SetYTrainFinder {
        receiver_name,
        found: false,
    };
    finder.visit_stmt(stmt);
    finder.found
}
