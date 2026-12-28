use super::{import_member, member, method, numpy_call, same};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, ExprLambda, Operator, helpers::any_over_expr};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/stateful-function-transformer",
    name: "stateful-function-transformer",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Learn scaling statistics during fit instead of recomputing them per batch.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(Expr::Lambda(lambda)) = call.arguments.find_argument_value("func", 0) else {
        return;
    };
    if member(checker, &call.func, "preprocessing") != Some("FunctionTransformer") {
        return;
    }
    let mut batch = false;
    let per_row = any_over_expr(&lambda.body, |e| {
        let Expr::Call(c) = e else { return false };
        if let Some(name) = method(c) {
            batch |= matches!(
                name,
                "mean" | "std" | "var" | "min" | "max" | "median" | "quantile"
            ) || (matches!(
                name,
                "percentile" | "nanmean" | "nanstd" | "nanmin" | "nanmax" | "amin" | "amax" | "ptp"
            ) && numpy_call(checker, c, name));
        }
        c.arguments
            .find_keyword("axis")
            .is_some_and(|kw| matches!(checker.slice(&kw.value), "1" | "-1"))
    });
    if !batch || per_row {
        return;
    }
    let fix = if call.arguments.len() == 1
        && !checker.indexer().comment_ranges().intersects(call.range())
    {
        scaler(checker, lambda).and_then(|name| {
            let import = import_member(checker, "sklearn.preprocessing", name, call.start())?;
            Some(Fix::unsafe_edits(
                Edit::range_replacement(format!("{name}()"), call.range()),
                import,
            ))
        })
    } else {
        None
    };
    checker.report_full(&RULE,RULE.severity,call.range(),"This function scales each prediction using its batch. Use StandardScaler or MinMaxScaler to learn statistics at fit.",fix);
}

fn scaler(checker: &Checker<'_>, lambda: &ExprLambda) -> Option<&'static str> {
    let params = lambda.parameters.as_ref()?;
    let param = params.args.first()?;
    let ratio = lambda.body.as_bin_op_expr()?;
    let centered = ratio.left.as_bin_op_expr()?;
    let input = &*centered.left;
    if params.len() != 1
        || param.default.is_some()
        || input.as_name_expr()?.id != param.parameter.name.as_str()
        || ratio.op != Operator::Div
        || centered.op != Operator::Sub
    {
        return None;
    }
    let statistic = |expr, name| reduction(checker, input, expr, name);
    if let Some(base) = statistic(&centered.right, "mean") {
        return same(base, statistic(&ratio.right, "std")?).then_some("StandardScaler");
    }
    let base = statistic(&centered.right, "min")?;
    let range = ratio.right.as_bin_op_expr()?;
    (range.op == Operator::Sub
        && same(base, statistic(&range.left, "max")?)
        && same(base, statistic(&range.right, "min")?))
    .then_some("MinMaxScaler")
}
fn reduction<'a>(
    checker: &Checker<'_>,
    input: &Expr,
    expr: &'a Expr,
    name: &str,
) -> Option<&'a Expr> {
    let call = expr.as_call_expr()?;
    let m = call.func.as_attribute_expr()?;
    if m.attr.as_str() != name {
        return None;
    }
    if same(&m.value, input) {
        return Some(&*m.value);
    }
    (numpy_call(checker, call, name) && same(call.arguments.find_positional(0)?, input))
        .then_some(&*m.value)
}
