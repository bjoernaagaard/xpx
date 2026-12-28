use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{CmpOp, Expr, ExprCall, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "xgboost/removed-gpu-hist",
    name: "removed-gpu-hist",
    pack: Pack::Xgboost,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Migrate the gpu_hist tree method removed in XGBoost 3.1.",
};

const MESSAGE: &str = "XGBoost 3.1 removed tree_method=\"gpu_hist\". Use tree_method=\"hist\" and set device to \"cuda\" or the intended CUDA device ordinal.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    let fix = if super::is_xgb_estimator_call(checker, call) {
        let Some(method) = args.find_keyword("tree_method") else {
            return;
        };
        if !literal(&method.value, "gpu_hist")
            || args
                .find_keyword("booster")
                .is_some_and(|kw| literal(&kw.value, "gblinear"))
        {
            return;
        }
        (args.len() == 1 && !checker.indexer().comment_ranges().intersects(args.range())).then(
            || {
                Fix::unsafe_edit(Edit::range_replacement(
                    r#"tree_method="hist", device="cuda""#.into(),
                    method.range(),
                ))
            },
        )
    } else {
        if !(super::is_xgboost_symbol(checker, &call.func, "train")
            || super::is_xgboost_symbol(checker, &call.func, "cv"))
            || !args
                .find_argument_value("params", 0)
                .is_some_and(gpu_params)
        {
            return;
        }
        None
    };
    if !super::expected_failure(checker, call, "XGBoostError") && !legacy_branch(checker, call) {
        checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
    }
}

fn literal(expr: &Expr, value: &str) -> bool {
    expr.as_string_literal_expr()
        .is_some_and(|s| s.value.to_str() == value)
}

fn gpu_params(expr: &Expr) -> bool {
    let Some(dict) = expr.as_dict_expr() else {
        return false;
    };
    let mut gpu = false;
    let mut linear = false;
    for item in &dict.items {
        match item
            .key
            .as_ref()
            .and_then(Expr::as_string_literal_expr)
            .map(|s| s.value.to_str())
        {
            Some("tree_method") => gpu = literal(&item.value, "gpu_hist"),
            Some("booster") => linear = literal(&item.value, "gblinear"),
            None => gpu = false,
            _ => {}
        }
    }
    gpu && !linear
}

fn version_operand(expr: &Expr) -> &Expr {
    if let Expr::Call(call) = expr
        && let [value] = call.arguments.args.as_slice()
    {
        value
    } else {
        expr
    }
}

fn legacy_branch(checker: &Checker<'_>, call: &ExprCall) -> bool {
    checker.semantic().current_statements().any(|stmt| {
        let Stmt::If(branch) = stmt else {
            return false;
        };
        ruff_python_ast::stmt_if::if_elif_branches(branch).any(|arm| {
            if !super::in_body(arm.body, call) {
                return false;
            }
            let Some(test) = arm.test.as_compare_expr() else {
                return false;
            };
            let [lhs, rhs] = test.operands.as_ref() else {
                return false;
            };
            test.ops.as_ref() == [CmpOp::Lt]
                && (literal(version_operand(rhs), "3.1") || literal(version_operand(rhs), "3.1.0"))
                && checker.with_eval_scope(super::guard_scope(checker, stmt), || {
                    super::is_xgboost_symbol(checker, version_operand(lhs), "__version__")
                })
        })
    })
}
