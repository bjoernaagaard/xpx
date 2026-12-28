use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{ArgOrKeyword, Expr, ExprCall, Stmt};
use ruff_python_semantic::BindingKind;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "xgboost/quantile-eval-without-train-ref",
    name: "quantile-eval-without-train-ref",
    pack: Pack::Xgboost,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Require evaluation quantile matrices to reference the training matrix.",
};

const MESSAGE: &str = "XGBoost train requires an evaluation QuantileDMatrix or ExtMemQuantileDMatrix to reference the training matrix. Construct it with ref set to the matrix passed as dtrain.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let args = &call.arguments;
    let Some(evals) = args.find_keyword("evals") else {
        return;
    };
    let Some(train) = args.find_argument_value("dtrain", 1) else {
        return;
    };
    if args.iter_source_order().any(ArgOrKeyword::is_variadic)
        || super::expected_failure(checker, call, "ValueError")
    {
        return;
    }
    let inline = matrix(checker, train);
    if !inline && !train.is_name_expr() {
        return;
    }
    for entry in super::sequence(&evals.value) {
        let Expr::Tuple(pair) = entry else {
            continue;
        };
        let [eval, _] = pair.elts.as_slice() else {
            continue;
        };
        if matches!((train, eval), (Expr::Name(a), Expr::Name(b)) if a.id == b.id) {
            continue;
        }
        let Some(ctor) = evaluation_matrix(checker, eval) else {
            continue;
        };
        let reference = ctor.arguments.find_keyword("ref");
        if let Some(kw) = reference
            && !kw.value.is_none_literal_expr()
            && !(kw.value.is_name_expr()
                && (inline || distinct_matrices(checker, train, &kw.value)))
        {
            continue;
        }
        let edit = reference_edit(checker, train, ctor);
        checker.report_full(
            &RULE,
            RULE.severity,
            entry.range(),
            MESSAGE,
            edit.map(Fix::unsafe_edit),
        );
    }
}

fn evaluation_matrix<'a>(checker: &Checker<'a>, eval: &'a Expr) -> Option<&'a ExprCall> {
    let ctor = if let Expr::Call(ctor) = eval {
        ctor
    } else {
        let semantic = checker.semantic();
        let assignment = super::previous(
            checker,
            semantic.current_statement(),
            semantic.current_statement_parent(),
        )?
        .as_assign_stmt()?;
        if !checker.all_assignments_match(eval, |value| value.range() == assignment.value.range()) {
            return None;
        }
        assignment.value.as_call_expr()?
    };
    (ctor.arguments.args.len() <= 2
        && !ctor
            .arguments
            .iter_source_order()
            .any(ArgOrKeyword::is_variadic)
        && is_quantile(checker, ctor))
    .then_some(ctor)
}

fn is_quantile(checker: &Checker<'_>, ctor: &ExprCall) -> bool {
    super::is_xgboost_symbol(checker, &ctor.func, "QuantileDMatrix")
        || super::is_xgboost_symbol(checker, &ctor.func, "ExtMemQuantileDMatrix")
}

fn matrix(checker: &Checker<'_>, expr: &Expr) -> bool {
    expr.as_call_expr().is_some_and(|ctor| {
        is_quantile(checker, ctor) || super::is_xgboost_symbol(checker, &ctor.func, "DMatrix")
    })
}

fn distinct_matrices<'a>(checker: &Checker<'a>, train: &'a Expr, reference: &'a Expr) -> bool {
    matches!((train, reference), (Expr::Name(a), Expr::Name(b)) if a.id != b.id)
        && checker.all_assignments_match(train, |value| matrix(checker, value))
        && checker.all_assignments_match(reference, |value| matrix(checker, value))
}

// A named evaluation matrix can be constructed before entering the scope of
// the train call. Only copy a stable local whose definition is already complete.
fn reference_edit(checker: &Checker<'_>, train: &Expr, ctor: &ExprCall) -> Option<Edit> {
    let name = train.as_name_expr()?;
    let semantic = checker.semantic();
    let id = semantic.only_binding(name)?;
    let binding = semantic.binding(id);
    if binding.scope != semantic.scope_id
        || semantic.scopes[binding.scope].get(&name.id) != Some(id)
        || semantic.rebinding_scopes(id).is_some()
        || (binding.scope.is_global() && name.id.starts_with('_'))
    {
        return None;
    }
    match binding.kind {
        BindingKind::Argument if binding.end() < ctor.start() => {}
        BindingKind::Assignment => {
            // Moving a read before a conditional train call requires an
            // unconditional initializer in the enclosing module or function.
            let stmt = binding.statement(semantic)?;
            if stmt.end() >= ctor.start()
                || !matches!(stmt, Stmt::Assign(_) | Stmt::AnnAssign(_))
                || !matches!(
                    semantic.parent_statement(binding.source?),
                    None | Some(Stmt::FunctionDef(_))
                )
            {
                return None;
            }
        }
        _ => return None,
    }
    let text = checker.slice(train);
    if let Some(kw) = ctor.arguments.find_keyword("ref") {
        Some(Edit::range_replacement(text.to_owned(), kw.value.range()))
    } else {
        super::append_option(checker, ctor, &format!("ref={text}"))
    }
}
