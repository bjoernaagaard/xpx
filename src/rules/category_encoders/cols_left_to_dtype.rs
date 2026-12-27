use super::{append_keyword, function_name, has_trivia, has_unpacking};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "category_encoders/cols-left-to-dtype",
    name: "cols-left-to-dtype",
    pack: Pack::CategoryEncoders,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Specify the columns to encode inside a column transformer.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, name: &str) {
    let shared = match name {
        "OneHotEncoder" | "OrdinalEncoder" | "TargetEncoder" => true,
        "BackwardDifferenceEncoder"
        | "BaseNEncoder"
        | "BinaryEncoder"
        | "CatBoostEncoder"
        | "CountEncoder"
        | "CountTargetEncoder"
        | "GLMMEncoder"
        | "GrayEncoder"
        | "HashingEncoder"
        | "HelmertEncoder"
        | "JamesSteinEncoder"
        | "LeaveOneOutEncoder"
        | "MEstimateEncoder"
        | "MultiHotEncoder"
        | "PolynomialEncoder"
        | "QuantileEncoder"
        | "RankHotEncoder"
        | "SumEncoder"
        | "SummaryEncoder"
        | "WOEEncoder" => false,
        _ => return,
    };
    let args = &call.arguments;
    if args.args.len() > 1 || has_unpacking(args)
        || args.find_keyword("cols").is_some() || args.find_keyword("mapping").is_some()
        || !matches!(checker.semantic().current_expression_parent(), Some(Expr::Tuple(_)))
        || !checker.semantic().current_expressions().skip(2).any(|expr| {
            matches!(expr, Expr::Call(outer) if matches!(function_name(&outer.func), Some("ColumnTransformer" | "make_column_transformer")))
        }) {return;}
    let alternative = if shared {
        " The scikit-learn class of the same name also encodes every selected column."
    } else {
        ""
    };
    let message = format!(
        "{name} without cols passes numeric columns selected by ColumnTransformer through unchanged. Pass cols=\"all\" on category_encoders 2.10 or later.{alternative}"
    );
    if !shared
        && !has_trivia(checker, args)
        && let Some(fix) = append_keyword(checker, args, "cols=\"all\"")
    {
        checker.report_with_fix(&RULE, call.range(), message, fix);
    } else {
        checker.report(&RULE, call.range(), message);
    }
}
