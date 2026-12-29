use ruff_python_ast::{
    Expr, Stmt, StmtFor,
    helpers::any_over_expr,
    visitor::{self, Visitor},
};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "lightgbm/lightgbm-manual-cv-loop",
    name: "lightgbm-manual-cv-loop",
    pack: Pack::Lightgbm,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Suggest lightgbm.cv for manual training loops over split indices.",
};

pub fn check<'a>(checker: &mut Checker<'a>, loop_stmt: &'a StmtFor) {
    let Some(index) = split_indices(checker, loop_stmt) else {
        return;
    };
    let mut evidence = FoldEvidence {
        checker,
        index,
        trained: false,
        indexed: false,
        pruning: false,
    };
    evidence.visit_body(&loop_stmt.body);
    if evidence.trained && evidence.indexed && !evidence.pruning {
        checker.report_fact(
            &RULE,
            loop_stmt.range(),
            "Use lightgbm.cv(..., folds=splitter) instead of calling lightgbm.train() per fold.",
            None,
            Evidence::note(
                index.range(),
                "Training split index used in a subscript in the fold body",
            ),
        );
    }
}

struct FoldEvidence<'c, 'a> {
    checker: &'c Checker<'a>,
    index: &'a ruff_python_ast::ExprName,
    trained: bool,
    indexed: bool,
    pruning: bool,
}

// Visit just this fold's executable body. Definitions and deferred expressions
// cannot establish that a training call runs once per fold.
impl<'a> Visitor<'a> for FoldEvidence<'_, 'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if !matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            visitor::walk_stmt(self, stmt);
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        let semantic = self.checker.semantic();
        match expr {
            Expr::Lambda(_) | Expr::Generator(_) => return,
            Expr::Call(call) => {
                self.pruning |= matches!(&*call.func, Expr::Attribute(a)
                    if matches!(a.attr.as_str(), "report" | "should_prune" | "LightGBMPruningCallback"))
                    || matches!(&*call.func, Expr::Name(n) if n.id == "LightGBMPruningCallback")
                    || (self.checker.resolves_unambiguously_to_any_module(
                        &call.func,
                        &["optuna", "optuna_integration"],
                    ) && semantic
                        .resolve_qualified_name(&call.func)
                        .is_some_and(|q| q.segments().last() == Some(&"LightGBMPruningCallback")));
                self.trained |= super::is_lightgbm_symbol(self.checker, &call.func, "train");
            }
            Expr::Subscript(sub) => {
                self.indexed |= any_over_expr(&sub.slice, |e| {
                    let Expr::Name(n) = e else {
                        return false;
                    };
                    n.id == self.index.id
                        && semantic
                            .resolve_name(n)
                            .is_some_and(|id| semantic.binding(id).range() == self.index.range())
                });
            }
            _ => {}
        }
        visitor::walk_expr(self, expr);
    }
}

fn split_indices<'a>(
    checker: &Checker<'_>,
    stmt: &'a StmtFor,
) -> Option<&'a ruff_python_ast::ExprName> {
    let iter = stmt.iter.as_call_expr()?;
    let target = stmt.target.as_tuple_expr()?;
    let (indices, split) = if checker
        .semantic()
        .match_builtin_expr(&iter.func, "enumerate")
    {
        let [_, Expr::Tuple(pair)] = target.elts.as_slice() else {
            return None;
        };
        let [inner] = iter.arguments.args.as_slice() else {
            return None;
        };
        (pair, inner.as_call_expr()?)
    } else {
        (target, iter)
    };
    let [Expr::Name(train), Expr::Name(test)] = indices.elts.as_slice() else {
        return None;
    };
    let method = split.func.as_attribute_expr()?;
    (method.attr.as_str() == "split" && train.id != test.id).then_some(train)
}
