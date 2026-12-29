use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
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
    if !super::expected_failure(checker, call, "XGBoostError")
        && !super::legacy_branch(checker, call, &["3.1", "3.1.0"])
    {
        checker.report_fact(
            &RULE,
            call.range(),
            MESSAGE,
            fix,
            Evidence::note(args.range(), "Tree method is gpu_hist"),
        );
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
