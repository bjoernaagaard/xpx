use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{
    Expr, ExprCall, Number, Operator, Stmt, comparable::ComparableExpr, helpers::any_over_body,
};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/array-split-rolling-origin",
    name: "array-split-rolling-origin",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Use TimeSeriesSplit for rolling-origin validation.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let [rows, Expr::BinOp(count)] = &*call.arguments.args else {
        return;
    };
    if count.op != Operator::Add
        || !integer(&count.right, 1)
        || !call.arguments.keywords.is_empty()
        || !checker.resolves_unambiguously_to_module(&call.func, "numpy")
        || !checker
            .semantic()
            .matches_qualified_name(&call.func, &["numpy", "array_split"])
    {
        return;
    }
    let rolling = checker.semantic().current_statements().any(|stmt| {
        matches!(stmt,Stmt::FunctionDef(f) if any_over_body(&f.body,|expr| prefix(expr,rows)))
    });
    if rolling {
        let k = checker.slice(&*count.left);
        checker.report(&RULE,call.range(),format!("Splitting rows into {k} + 1 blocks and training on each prefix is rolling-origin cross-validation. Use sklearn.model_selection.TimeSeriesSplit(n_splits={k}) to generate the indices."));
    }
}

fn prefix(expr: &Expr, rows: &Expr) -> bool {
    let Expr::Subscript(sub) = expr else {
        return false;
    };
    let Expr::Slice(slice) = &*sub.slice else {
        return false;
    };
    let Some(Expr::Subscript(first)) = slice.upper.as_deref() else {
        return false;
    };
    slice.lower.is_none()
        && slice.step.is_none()
        && first.value.is_subscript_expr()
        && integer(&first.slice, 0)
        && ComparableExpr::from(&*sub.value) == ComparableExpr::from(rows)
}

fn integer(expr: &Expr, expected: i64) -> bool {
    matches!(expr,Expr::NumberLiteral(n) if matches!(&n.value,Number::Int(i) if i.as_i64()==Some(expected)))
}
