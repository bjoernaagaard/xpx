use super::sklearn_name;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::last_identifier;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, helpers::any_over_expr};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "category_encoders/nan-into-pipeline",
    name: "nan-into-pipeline",
    pack: Pack::CategoryEncoders,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Check for missing values passed to pipeline steps.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, name: &str) {
    let count_none = call
        .arguments
        .find_keyword("handle_unknown")
        .filter(|kw| name == "CountEncoder" && kw.value.is_none_literal_expr());
    let returns_nan = call.arguments.keywords.iter().any(|kw| {
        matches!(kw.arg.as_deref(), Some("handle_missing" | "handle_unknown"))
            && matches!(&kw.value, Expr::StringLiteral(s) if s.value.to_str() == "return_nan")
    });
    if count_none.is_none() && !returns_nan {
        return;
    }
    if !checker.semantic().current_expressions().skip(1).any(|expr| {
        matches!(expr,Expr::Call(pipe) if matches!(sklearn_name(checker,pipe),Some("Pipeline"|"make_pipeline"))
            && !any_over_expr(expr,tolerates_nan))
    }) {return;}
    let fix = count_none.map(|kw| {
        Fix::unsafe_edit(Edit::range_replacement(
            "\"value\"".into(),
            kw.value.range(),
        ))
    });
    checker.report_full(&RULE,RULE.severity,call.range(),format!("{name} can pass NaN to a pipeline step that rejects it. Use \"value\" or put an imputer after the encoder."),fix);
}

fn tolerates_nan(expr: &Expr) -> bool {
    last_identifier(expr).is_some_and(|name| {
        [
            "Imputer",
            "HistGradientBoosting",
            "XGB",
            "LGBM",
            "CatBoostClassifier",
            "CatBoostRegressor",
            "fillna",
        ]
        .iter()
        .any(|part| name.contains(part))
    })
}
