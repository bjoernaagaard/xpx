use super::{handles_errors, sklearn_name};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::last_identifier;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, helpers::any_over_body};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "category_encoders/named-cols-after-array-step",
    name: "named-cols-after-array-step",
    pack: Pack::CategoryEncoders,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Preserve column names after array-producing pipeline steps.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, name: &str) {
    let Some(kw) = call.arguments.find_keyword("cols") else {
        return;
    };
    if !matches!(&kw.value, Expr::List(cols) if cols.elts.iter().any(Expr::is_string_literal_expr))
    {
        return;
    }
    let Some(step) = preceding_step(checker, call) else {
        return;
    };
    if handles_errors(checker)
        || any_over_body(
            checker.module_body(),
            |expr| matches!(expr,Expr::Call(c) if last_identifier(&c.func)==Some("set_output") || c.arguments.find_keyword("transform_output").is_some()),
        )
    {
        return;
    }
    let fix = Fix::unsafe_edit(Edit::insertion(
        ".set_output(transform=\"pandas\")".into(),
        step.end(),
    ));
    checker.report_with_fix(&RULE,call.range(),format!("{name} needs named columns but an earlier pipeline step returns an array. Set its output to pandas or put the encoder first."),fix);
}

fn preceding_step<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> Option<&'a ExprCall> {
    let mut parents = checker.semantic().current_expressions().skip(1);
    match parents.next()? {
        Expr::Call(pipe) if sklearn_name(checker, pipe) == Some("make_pipeline") => pipe
            .arguments
            .args
            .iter()
            .rev()
            .filter(|arg| arg.end() <= call.start())
            .find_map(|arg| array_step(checker, arg)),
        Expr::Tuple(step) => {
            let Expr::List(steps) = parents.next()? else {
                return None;
            };
            let Expr::Call(pipe) = parents.next()? else {
                return None;
            };
            if sklearn_name(checker, pipe) != Some("Pipeline") {
                return None;
            }
            steps
                .elts
                .iter()
                .rev()
                .filter(|s| s.end() <= step.start())
                .find_map(|expr| {
                    expr.as_tuple_expr()?
                        .elts
                        .iter()
                        .find_map(|arg| array_step(checker, arg))
                })
        }
        _ => None,
    }
}

fn array_step<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a ExprCall> {
    let call = expr.as_call_expr()?;
    matches!(
        sklearn_name(checker, call)?,
        "SimpleImputer"
            | "KNNImputer"
            | "IterativeImputer"
            | "StandardScaler"
            | "MinMaxScaler"
            | "MaxAbsScaler"
            | "RobustScaler"
            | "Normalizer"
            | "PowerTransformer"
            | "QuantileTransformer"
            | "KBinsDiscretizer"
            | "PolynomialFeatures"
            | "ColumnTransformer"
            | "make_column_transformer"
    )
    .then_some(call)
}
