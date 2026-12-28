use super::{any_arg, called, evaluates, has_call, indexed_by, member, method, single_arg};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{
    CmpOp, Expr, ExprCall, Stmt, StmtFor,
    helpers::{any_over_body, any_over_expr},
};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/manual-cv-loop",
    name: "manual-cv-loop",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use cross-validation tools for repeated fitting and evaluation.",
};

pub fn check(checker: &mut Checker<'_>, stmt: &Stmt) {
    let (body, for_loop) = match stmt {
        Stmt::For(f) => (f.body.as_slice(), Some(f)),
        Stmt::While(w) => (w.body.as_slice(), None),
        _ => return,
    };
    if has_call(body, |c| {
        matches!(
            method(c),
            Some("report" | "should_prune" | "partial_fit" | "conformalize" | "fit_conformalize")
        )
    }) {
        return;
    }
    let range=for_loop.is_some_and(|f|matches!(&*f.iter,Expr::Call(c) if checker.semantic().match_builtin_expr(&c.func,"range")));
    let index = for_loop
        .and_then(|f| f.target.as_name_expr())
        .map(|n| n.id.as_str());
    let message = if index.is_some_and(|name| sweep(checker, body, name)) {
        "This loop runs cross-validation for each parameter value. Use GridSearchCV or RandomizedSearchCV."
    } else if !has_call(body, fits) {
        return;
    } else if for_loop.is_some_and(|f| folds(checker, f)) {
        "Use cross_validate or cross_val_predict with these folds to clone the estimator for each fit."
    } else if has_call(body, evaluates)
        && ((!range && date_windows(body))
            || index.is_some_and(|name| cutoffs(body, name) || (range && expanding(body, name))))
    {
        "Use a time-aware splitter with cross_validate for these training and validation windows."
    } else {
        return;
    };
    checker.report(&RULE, stmt.range(), message);
}

fn fits(c: &ExprCall) -> bool {
    matches!(method(c), Some("fit" | "fit_transform"))
}

fn folds(checker: &Checker<'_>, f: &StmtFor) -> bool {
    let Some(target) = f.target.as_tuple_expr() else {
        return false;
    };
    let [first, second] = target.elts.as_slice() else {
        return false;
    };
    let (train, test, iter) = match &*f.iter {
        Expr::Call(c) if checker.semantic().match_builtin_expr(&c.func, "enumerate") => {
            let (Expr::Tuple(pair), Some(iter)) = (second, single_arg(c)) else {
                return false;
            };
            let [train, test] = pair.elts.as_slice() else {
                return false;
            };
            (train, test, iter)
        }
        Expr::Call(c) if called(c) == Some("zip") || method(c) == Some("items") => return false,
        iter => (first, second, iter),
    };
    let (Expr::Name(tr), Expr::Name(te)) = (train, test) else {
        return false;
    };
    if matches!(iter,Expr::Call(c) if method(c)==Some("split")) {
        return !any_over_expr(
            iter,
            |e| matches!(e,Expr::Call(c) if called(c)==Some("WalkForward")&&matches!(c.arguments.find_keyword("expand_train").map(|k|&k.value),Some(Expr::BooleanLiteral(b)) if b.value)),
        ) && any_over_body(&f.body, |e| indexed_by(e, &tr.id));
    }
    has_call(&f.body, |c| {
        fits(c) && any_arg(c, |e| indexed_by(e, &tr.id))
    }) && has_call(&f.body, |c| {
        (evaluates(c)
            || method(c) == Some("predict_log_proba")
            || member(checker, &c.func, "inspection") == Some("permutation_importance"))
            && any_arg(c, |e| indexed_by(e, &te.id))
    })
}

fn sweep(checker: &Checker<'_>, body: &[Stmt], name: &str) -> bool {
    let param = |e: &Expr| matches!(e,Expr::Name(n) if n.id==name);
    has_call(body, |c| {
        matches!(
            member(checker, &c.func, "model_selection"),
            Some("cross_val_score" | "cross_validate")
        )
    }) && has_call(body, |c| {
        (method(c) == Some("set_params") && any_arg(c, param))
            || c.arguments.keywords.iter().any(|k| {
                !matches!(
                    k.arg.as_deref(),
                    None | Some(
                        "cv" | "scoring"
                            | "n_jobs"
                            | "groups"
                            | "verbose"
                            | "return_train_score"
                            | "return_estimator"
                            | "error_score"
                            | "pre_dispatch"
                            | "params"
                    )
                ) && any_over_expr(&k.value, param)
            })
    })
}

fn date_windows(body: &[Stmt]) -> bool {
    any_over_body(
        body,
        |e| matches!(e,Expr::Subscript(s) if matches!(&*s.value,Expr::Attribute(a) if a.attr.as_str()=="loc")&&matches!(&*s.slice,Expr::Slice(slice) if slice.step.is_none()&&matches!(slice.upper.as_deref(),Some(Expr::Name(_))))),
    )
}

fn cutoffs(body: &[Stmt], name: &str) -> bool {
    let has = |ops: &[CmpOp]| {
        any_over_body(
            body,
            |e| matches!(e,Expr::Compare(c) if matches!(&*c.ops,[op] if ops.contains(op))&&matches!(&*c.operands,[_,Expr::Name(n)] if n.id==name)),
        )
    };
    has(&[CmpOp::Lt, CmpOp::LtE]) && has(&[CmpOp::Gt, CmpOp::GtE])
}

fn expanding(body: &[Stmt], name: &str) -> bool {
    let index = |e: &Expr| matches!(e,Expr::Name(n) if n.id==name);
    any_over_body(
        body,
        |e| matches!(e,Expr::Subscript(s) if matches!(&*s.slice,Expr::Slice(slice) if slice.step.is_none()&&slice.upper.as_deref().is_some_and(index))),
    ) && any_over_body(
        body,
        |e| matches!(e,Expr::Subscript(s) if index(&s.slice)||matches!(&*s.slice,Expr::Slice(slice) if slice.step.is_none()&&slice.lower.as_deref().is_some_and(index))),
    )
}
