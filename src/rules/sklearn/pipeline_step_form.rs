use super::{called, member, single_arg};
use crate::checker::Checker;
use crate::edits::has_comment_or_continuation;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, ExprList};
use ruff_text_size::{Ranged, TextRange, TextSize};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/pipeline-step-form",
    name: "pipeline-step-form",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Check pipeline step names, argument forms and intermediate samplers.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    match member(checker, &call.func, "pipeline") {
        Some(kind @ ("make_pipeline" | "make_union")) => {
            if let Some(Expr::List(list)) = single_arg(call) {
                let fix =
                    (!has_comment_or_continuation(checker, call.arguments.range())).then(|| {
                        let inner = TextRange::new(
                            list.start() + TextSize::new(1),
                            list.end() - TextSize::new(1),
                        );
                        Fix::unsafe_edit(Edit::range_replacement(
                            format!("({})", checker.slice(inner)),
                            call.arguments.range(),
                        ))
                    });
                checker.report_full(&RULE,RULE.severity,call.range(),format!("{kind} takes separate steps. Remove the square brackets to avoid TypeError at fit."),fix);
            }
            if kind == "make_pipeline" {
                let steps = &call.arguments.args;
                for step in steps.iter().take(steps.len().saturating_sub(1)) {
                    sampler(checker, step);
                }
            }
        }
        Some("Pipeline") => {
            if let Some(Expr::List(list)) = call.arguments.args.first()
                && list.elts.iter().any(Expr::is_call_expr)
            {
                checker.report(&RULE,call.range(),"Pipeline needs (name, estimator) pairs. Name each step or pass the estimators to make_pipeline.");
            }
            named_steps(checker, call, true);
        }
        Some("FeatureUnion") => named_steps(checker, call, false),
        _ if member(checker, &call.func, "compose") == Some("ColumnTransformer") => {
            named_steps(checker, call, false);
        }
        _ => {}
    }
}

fn named_steps(checker: &mut Checker<'_>, call: &ExprCall, pipeline: bool) {
    let args = &call.arguments;
    let lists = args.args.first().into_iter().chain(
        args.keywords
            .iter()
            .filter(|k| {
                matches!(
                    k.arg.as_deref(),
                    Some("steps" | "transformers" | "transformer_list")
                )
            })
            .map(|k| &k.value),
    );
    for list in lists.filter_map(Expr::as_list_expr) {
        inspect_list(checker, list, pipeline);
    }
}

fn inspect_list(checker: &mut Checker<'_>, list: &ExprList, pipeline: bool) {
    let mut pairs = list.elts.iter().filter_map(Expr::as_tuple_expr).peekable();
    while let Some(pair) = pairs.next() {
        if let Some(Expr::StringLiteral(name)) = pair.elts.first()
            && name.value.to_str().contains("__")
        {
            checker.report(&RULE,name.range(),"Step names cannot contain __ because set_params splits names there. Use one underscore.");
        }
        if pipeline
            && pairs.peek().is_some()
            && let Some(step) = pair.elts.get(1)
        {
            sampler(checker, step);
        }
    }
}

fn sampler(checker: &mut Checker<'_>, step: &Expr) {
    let Expr::Call(call) = step else { return };
    let path = checker.semantic().resolve_qualified_name(&call.func);
    let name = match path
        .as_ref()
        .map(ruff_python_ast::name::QualifiedName::segments)
    {
        Some(["imblearn", .., name])
            if checker.resolves_unambiguously_to_module(&call.func, "imblearn") =>
        {
            Some(*name)
        }
        None => called(call),
        _ => None,
    };
    if matches!(
        name,
        Some(
            "SMOTE"
                | "SMOTENC"
                | "SMOTEN"
                | "ADASYN"
                | "BorderlineSMOTE"
                | "SVMSMOTE"
                | "KMeansSMOTE"
                | "RandomOverSampler"
                | "RandomUnderSampler"
                | "NearMiss"
                | "TomekLinks"
                | "EditedNearestNeighbours"
                | "RepeatedEditedNearestNeighbours"
                | "AllKNN"
                | "CondensedNearestNeighbour"
                | "OneSidedSelection"
                | "NeighbourhoodCleaningRule"
                | "InstanceHardnessThreshold"
                | "ClusterCentroids"
                | "SMOTEENN"
                | "SMOTETomek"
        )
    ) && !super::imports_module(checker, "imblearn", "pipeline")
    {
        checker.report(&RULE, step.range(),"This sampler cannot be an intermediate scikit-learn step. Use imblearn.pipeline to resample training rows only.");
    }
}
