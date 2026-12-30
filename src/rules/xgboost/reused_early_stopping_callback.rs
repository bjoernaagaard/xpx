use ruff_diagnostics::{Edit, Fix, IsolationLevel};
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::diagnostic::IMPORT_ALIAS_ISOLATION_GROUP;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::enclosing_suite;

pub static RULE: RuleMeta = RuleMeta {
    id: "xgboost/reused-early-stopping-callback",
    name: "reused-early-stopping-callback",
    pack: Pack::Xgboost,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid reusing a stateful EarlyStopping callback across training runs.",
};

const MESSAGE: &str = "XGBoost EarlyStopping retains state from the previous fit when this loop reuses it. Create a fresh callback inside the loop before each train call.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Some(callbacks) = call.arguments.find_keyword("callbacks") else {
        return;
    };
    let Some(assignment) = before_loop(checker, call) else {
        return;
    };
    let [Expr::Name(target)] = assignment.targets.as_slice() else {
        return;
    };
    let Some(ctor) = assignment.value.as_call_expr() else {
        return;
    };
    if !super::is_xgboost_symbol(checker, &ctor.func, "EarlyStopping") {
        return;
    }
    for item in super::sequence(&callbacks.value) {
        if !matches!(item, Expr::Name(name) if name.id == target.id)
            || !checker.all_assignments_match(item, |value| value.range() == ctor.range())
        {
            continue;
        }
        // Re-evaluating an arbitrary options expression inside the loop can change its meaning.
        let fix = ctor
            .arguments
            .iter_source_order()
            .all(|arg| arg.value().is_literal_expr())
            .then(|| {
                Fix::unsafe_edit(Edit::range_replacement(
                    checker.slice(ctor).into(),
                    item.range(),
                ))
                // A concurrent import rename cannot update the newly copied constructor.
                .isolate(IsolationLevel::Group(IMPORT_ALIAS_ISOLATION_GROUP))
            });
        checker.report_fact(
            &RULE,
            item.range(),
            MESSAGE,
            fix,
            Evidence::note(ctor.range(), "EarlyStopping constructed before the loop"),
        );
    }
}

fn before_loop<'a>(
    checker: &Checker<'a>,
    call: &ExprCall,
) -> Option<&'a ruff_python_ast::StmtAssign> {
    let semantic = checker.semantic();
    if semantic.current_expressions().any(Expr::is_lambda_expr) {
        return None;
    }
    let id = semantic.current_statement_ids().find(|&id| {
        matches!(
            semantic.statement(id),
            Stmt::For(_) | Stmt::ClassDef(_) | Stmt::FunctionDef(_)
        )
    })?;
    let stmt = semantic.statement(id);
    let Stmt::For(loop_stmt) = stmt else {
        return None;
    };
    if !super::in_body(&loop_stmt.body, call) {
        return None;
    }
    enclosing_suite(checker, stmt, semantic.parent_statement(id))?
        .previous_sibling()?
        .as_assign_stmt()
}
