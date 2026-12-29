use ruff_python_ast::traversal::{EnclosingSuite, suite};
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::hierarchicalforecast::hf_callable;
use crate::rules::linearmodels::has_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "hierarchicalforecast/mintrace-without-insample",
    name: "mintrace-without-insample",
    pack: Pack::Hierarchicalforecast,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "MinTrace shrinkage reconciliation requires in-sample residuals via Y_df.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, receiver: &'a Expr) {
    if !checker.is_rule_enabled(&RULE) || has_unpacking(&call.arguments) {
        return;
    }

    // Skip when Y_df is provided positionally (4th arg) or as a non-None keyword, or temporal reconciliation.
    if call.arguments.args.len() >= 4 {
        return;
    }
    if let Some(kw) = call.arguments.find_keyword("Y_df")
        && !matches!(kw.value, Expr::NoneLiteral(_))
    {
        return;
    }
    if let Some(kw) = call.arguments.find_keyword("temporal")
        && !matches!(kw.value, Expr::BooleanLiteral(ref b) if !b.value)
    {
        return;
    }

    let is_shrinkage = is_shrinkage_reconciler(checker, receiver)
        || is_adjacent_shrinkage_reconciler(checker, call, receiver);
    if !is_shrinkage {
        return;
    }

    let message = "This MinTrace method needs in-sample residuals to estimate forecast error covariance. Pass Y_df with the observed targets and the fitted values of the base models.";
    checker.report_fact(
        &RULE,
        call.range(),
        message,
        None,
        Evidence::note(
            checker.receiver_origin(receiver),
            "Reconciler includes MinTrace with mint_shrink",
        ),
    );
}

fn is_direct_stmt_call(stmt: &Stmt, call: &ExprCall) -> bool {
    let range = call.range();
    match stmt {
        Stmt::Expr(expr_stmt) => expr_stmt.value.range() == range,
        Stmt::Return(ret_stmt) => ret_stmt
            .value
            .as_deref()
            .is_some_and(|val| val.range() == range),
        Stmt::Assign(assign) => assign.value.range() == range,
        Stmt::AnnAssign(ann) => ann.value.as_deref().is_some_and(|val| val.range() == range),
        _ => false,
    }
}

fn is_adjacent_shrinkage_reconciler<'a>(
    checker: &Checker<'a>,
    call: &'a ExprCall,
    receiver: &'a Expr,
) -> bool {
    let Expr::Name(name) = receiver else {
        return false;
    };
    let semantic = checker.semantic();
    let stmt = semantic.current_statement();
    if !is_direct_stmt_call(stmt, call) {
        return false;
    }
    let Some(binding_id) = semantic.resolve_name(name) else {
        return false;
    };
    let binding_range = semantic.binding(binding_id).range();
    let enclosing = match semantic.current_statement_parent() {
        Some(parent) => suite(stmt, parent),
        None => EnclosingSuite::new(checker.module_body(), stmt.into()),
    };
    let Some(prev) = enclosing.and_then(|s| s.previous_sibling()) else {
        return false;
    };
    match prev {
        Stmt::Assign(assign)
            if assign.targets.len() == 1
                && matches!(
                    &assign.targets[0],
                    Expr::Name(target) if target.id == name.id && target.range() == binding_range
                ) =>
        {
            is_shrinkage_reconciler(checker, &assign.value)
        }
        Stmt::AnnAssign(ann)
            if matches!(
                ann.target.as_ref(),
                Expr::Name(target) if target.id == name.id && target.range() == binding_range
            ) =>
        {
            ann.value
                .as_deref()
                .is_some_and(|val| is_shrinkage_reconciler(checker, val))
        }
        _ => false,
    }
}

fn is_shrinkage_reconciler<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    let Expr::Call(ctor) = expr else {
        return false;
    };
    if hf_callable(checker, &ctor.func) != Some("HierarchicalReconciliation") {
        return false;
    }
    let Some(reconcilers) = ctor.arguments.find_argument_value("reconcilers", 0) else {
        return false;
    };
    let elts = match reconcilers {
        Expr::List(list) => list.elts.as_slice(),
        Expr::Tuple(tuple) => tuple.elts.as_slice(),
        _ => return false,
    };
    elts.iter().any(|elt| is_mintrace_shrink(checker, elt))
}

fn is_mintrace_shrink<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    if hf_callable(checker, &call.func) != Some("MinTrace") {
        return false;
    }
    matches!(
        call.arguments.find_argument_value("method", 0),
        Some(Expr::StringLiteral(method)) if method.value.to_str() == "mint_shrink"
    )
}
