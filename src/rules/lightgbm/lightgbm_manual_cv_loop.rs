use ruff_python_ast::{
    Expr, Stmt, StmtFor,
    helpers::{any_over_expr, any_over_stmt},
};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "lightgbm/lightgbm-manual-cv-loop",
    name: "lightgbm-manual-cv-loop",
    pack: Pack::Lightgbm,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Suggest lightgbm.cv for manual training loops over split indices.",
};

pub fn check(checker: &mut Checker<'_>, loop_stmt: &StmtFor) {
    let Some((index, splitter)) = split_indices(checker, loop_stmt) else {
        return;
    };
    let mut trained = false;
    let mut indexed = false;
    for stmt in &loop_stmt.body {
        if matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            continue;
        }
        let pruning = any_over_stmt(stmt, |expr| {
            match expr {
                Expr::Call(call) => {
                    if matches!(
                        call.func.as_attribute_expr().map(|a| a.attr.as_str()),
                        Some("report" | "should_prune" | "LightGBMPruningCallback")
                    ) || matches!(&*call.func, Expr::Name(n) if n.id == "LightGBMPruningCallback")
                    {
                        return true;
                    }
                    trained |= super::is_lightgbm_symbol(checker, &call.func, "train");
                }
                Expr::Subscript(sub) => {
                    indexed |=
                        any_over_expr(&sub.slice, |e| matches!(e, Expr::Name(n) if n.id == index));
                }
                _ => {}
            }
            false
        });
        if pruning {
            return;
        }
    }
    if trained && indexed {
        let splitter = checker.slice(splitter);
        let message = format!(
            "Use lightgbm.cv(..., folds={splitter}) instead of calling lightgbm.train() per fold over {splitter}.split()."
        );
        checker.report(&RULE, loop_stmt.range(), message);
    }
}

fn split_indices<'a>(checker: &Checker<'_>, stmt: &'a StmtFor) -> Option<(&'a str, &'a Expr)> {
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
    (method.attr.as_str() == "split" && train.id != test.id)
        .then_some((train.id.as_str(), &method.value))
}
