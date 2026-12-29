use super::{any_arg, called, import_member, member};
use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::pandas::lists_every_argument;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, token::parenthesized_range};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/unscaled-pipeline-estimator",
    name: "unscaled-pipeline-estimator",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Scale features before a scale-sensitive pipeline estimator.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(kind @ ("Pipeline" | "make_pipeline")) = member(checker, &call.func, "pipeline")
    else {
        return;
    };
    if !lists_every_argument(&call.arguments)
        || crate::rules::cvxpy::ambiguous_class_binding(checker, &call.func)
        || any_arg(call, |e| scaler(checker, e))
    {
        return;
    }
    let named = kind == "Pipeline";
    let args = &call.arguments;
    let step = if named {
        let Some(Expr::List(steps)) = args.find_argument_value("steps", 0) else {
            return;
        };
        if steps.elts.iter().any(|e| {
            let Some(pair) = e.as_tuple_expr() else {
                return true;
            };
            !matches!(pair.elts.as_slice(), [Expr::StringLiteral(label), value]
                if label.value.to_str() != "scaler" && explicit_step(value))
        }) {
            return;
        }
        steps
            .elts
            .iter()
            .find(|step| {
                step.as_tuple_expr()
                    .and_then(|pair| pair.elts.get(1))
                    .is_some_and(|value| sensitive(checker, value))
            })
            .map(|step| (step, steps.into()))
    } else {
        if !args.args.iter().all(explicit_step) {
            return;
        }
        args.args
            .iter()
            .find(|e| sensitive(checker, e))
            .map(|step| (step, args.into()))
    };
    let Some((step, parent)) = step else {
        let mut origin = None;
        any_arg(call, |expr| {
            origin = sensitive(checker, expr).then(|| expr.range());
            origin.is_some()
        });
        if let Some(origin) = origin {
            checker.report_fact(
                &RULE,
                call.range(),
                RULE.summary,
                None,
                Evidence::note(
                    origin,
                    "scikit-learn pipeline contains a scale-sensitive estimator",
                ),
            );
        }
        return;
    };
    let start = parenthesized_range(step.into(), parent, checker.tokens())
        .map_or(step.start(), ruff_text_size::TextRange::start);
    let insert = if named {
        r#"("scaler", StandardScaler()), "#
    } else {
        "StandardScaler(), "
    };
    let fix = if named
        && checker
            .semantic()
            .current_expressions()
            .any(Expr::is_f_string_expr)
    {
        None
    } else {
        import_member(checker, "sklearn.preprocessing", "StandardScaler", start)
            .map(|imports| Fix::unsafe_edits(Edit::insertion(insert.into(), start), imports))
    };
    let message = "This estimator is sensitive to feature scale. Add a scaler such as StandardScaler or RobustScaler before it in the pipeline.";
    checker.report_fact(
        &RULE,
        step.range(),
        message,
        fix,
        Evidence::note(
            step.range(),
            "scikit-learn pipeline contains a scale-sensitive estimator",
        ),
    );
}

// A dynamic step can already scale the inputs.
fn explicit_step(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Call(_) | Expr::NoneLiteral(_) | Expr::StringLiteral(_)
    )
}

fn sensitive(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::Call(call) = expr else { return false };
    checker.resolves_unambiguously_to_module(&call.func, "sklearn")
        && !crate::rules::cvxpy::ambiguous_class_binding(checker, &call.func)
        && checker
            .semantic()
            .resolve_qualified_name(&call.func)
            .is_some_and(|q| {
                matches!(
                    q.segments(),
                    [
                        "sklearn",
                        "svm",
                        "SVR" | "SVC" | "NuSVR" | "NuSVC" | "LinearSVR" | "LinearSVC"
                    ] | [
                        "sklearn",
                        "neighbors",
                        "KNeighborsRegressor"
                            | "KNeighborsClassifier"
                            | "RadiusNeighborsRegressor"
                            | "RadiusNeighborsClassifier"
                    ] | [
                        "sklearn",
                        "neural_network",
                        "MLPRegressor" | "MLPClassifier"
                    ] | ["sklearn", "linear_model", "SGDRegressor" | "SGDClassifier"]
                        | ["sklearn", "kernel_ridge", "KernelRidge"]
                )
            })
}

fn scaler(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::Call(call) = expr else { return false };
    let qualified = checker.semantic().resolve_qualified_name(&call.func);
    matches!(
        qualified
            .as_ref()
            .and_then(|q| q.segments().last().copied())
            .or_else(|| called(call)),
        Some(
            "StandardScaler"
                | "RobustScaler"
                | "MinMaxScaler"
                | "MaxAbsScaler"
                | "QuantileTransformer"
                | "PowerTransformer"
                | "Normalizer"
                | "ColumnTransformer"
                | "make_column_transformer"
                | "GroupedTransformer"
                | "TfidfVectorizer"
                | "CountVectorizer"
                | "HashingVectorizer"
        )
    )
}
