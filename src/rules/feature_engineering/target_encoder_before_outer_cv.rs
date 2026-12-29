use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::{fresh_value, local_binding, resolved};
use crate::edits::{ImportTarget, resolve_or_import};
use crate::rules::pandas::{has_only_literals, lists_every_argument, method_call};
use ruff_diagnostics::{Edit, Fix};

pub static RULE: RuleMeta = RuleMeta {
    id: "feature-engineering/target-encoder-before-outer-cv",
    name: "target-encoder-before-outer-cv",
    pack: Pack::FeatureEngineering,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Fit the target encoder inside outer cross-validation.",
};

pub fn check<'a>(checker: &mut Checker<'a>, cv: &'a ExprCall) {
    let Some(offset) = validation(checker, cv) else {
        return;
    };
    let Some(features) = cv.arguments.find_argument_value("X", offset) else {
        return;
    };
    let Some(target) = cv.arguments.find_argument_value("y", offset + 1) else {
        return;
    };
    let Some(transform) = fresh_value(checker, features) else {
        return;
    };
    let Some((method, args)) = method_call(transform) else {
        return;
    };
    if !lists_every_argument(args) {
        return;
    }
    let Some(x) = args
        .find_argument_value("X", 0)
        .filter(|x| local_binding(checker, x).is_some())
    else {
        return;
    };
    let Some(encoder) = fresh_value(checker, &method.value).or_else(|| {
        (method.attr.as_str() == "transform")
            .then(|| previous_fit(checker, &method.value))
            .flatten()
    }) else {
        return;
    };
    let (ctor, fit) = match method.attr.as_str() {
        "fit_transform" => (encoder, args),
        "transform" => {
            let Some((fit, fit_args)) = method_call(encoder) else {
                return;
            };
            if fit.attr.as_str() != "fit"
                || !lists_every_argument(fit_args)
                || fit_args
                    .find_argument_value("X", 0)
                    .and_then(Expr::as_name_expr)
                    .is_none_or(|n| !crate::rules::pandas::is_name(x, &n.id))
            {
                return;
            }
            (&*fit.value, fit_args)
        }
        _ => return,
    };
    if !fresh_value(checker, ctor)
        .and_then(Expr::as_call_expr)
        .is_some_and(|c| {
            resolved(
                checker,
                &c.func,
                &["sklearn", "preprocessing", "TargetEncoder"],
            ) && lists_every_argument(&c.arguments)
        })
        || fit
            .find_argument_value("y", 1)
            .and_then(Expr::as_name_expr)
            .is_none_or(|n| !crate::rules::pandas::is_name(target, &n.id))
        || !same_input(checker, target, fit.find_argument_value("y", 1), cv)
        || !same_input(checker, x, fit.find_argument_value("X", 0), cv)
    {
        return;
    }
    let fix = if offset == 1
        && features.is_call_expr()
        && method.attr.as_str() == "fit_transform"
        && args.len() == 2
    {
        pipeline(checker, cv, features, &method.value, checker.slice(x))
    } else {
        None
    };
    checker.report_full(&RULE, RULE.severity, transform.range(), RULE.summary, fix);
}

// A second reference between fitting and scoring could mutate or alias
// either input. Accept only the two reads participating in this workflow.
fn same_input(checker: &Checker<'_>, value: &Expr, fitted: Option<&Expr>, cv: &ExprCall) -> bool {
    let (Some(binding), Some(fitted)) = (local_binding(checker, value), fitted) else {
        return false;
    };
    binding.references().all(|id| {
        let r = checker.semantic().reference(id);
        r.start() >= cv.end() || r.range() == fitted.range() || r.range() == value.range()
    })
}

// A separate fit must be the only preceding use of this encoder, and
// must execute unconditionally before transform in the same scope.
fn previous_fit<'a>(checker: &Checker<'a>, encoder: &Expr) -> Option<&'a Expr> {
    let sem = checker.semantic();
    let mut previous = local_binding(checker, encoder)?
        .references()
        .map(|id| sem.reference(id))
        .filter(|r| r.start() < encoder.start());
    let reference = previous.next()?;
    let node = reference.expression_id()?;
    if previous.next().is_some()
        || reference.scope_id() != sem.scope_id
        || !matches!(
            sem.parent_statement(node),
            None | Some(ruff_python_ast::Stmt::FunctionDef(_))
        )
    {
        return None;
    }
    let fit = &sem.statement(node).as_expr_stmt()?.value;
    let (method, _) = method_call(fit)?;
    (method.value.range() == reference.range() && fit.end() < encoder.start()).then_some(fit)
}

fn validation<'a>(checker: &Checker<'a>, cv: &'a ExprCall) -> Option<usize> {
    if let Some(method) = cv.func.as_attribute_expr()
        && method.attr.as_str() == "fit"
    {
        let search = fresh_value(checker, &method.value)?.as_call_expr()?;
        if !lists_every_argument(&search.arguments) {
            return None;
        }
        return [
            "GridSearchCV",
            "RandomizedSearchCV",
            "HalvingGridSearchCV",
            "HalvingRandomSearchCV",
        ]
        .iter()
        .any(|name| resolved(checker, &search.func, &["sklearn", "model_selection", name]))
        .then_some(0);
    }
    [
        "cross_val_score",
        "cross_validate",
        "cross_val_predict",
        "learning_curve",
        "validation_curve",
        "permutation_test_score",
    ]
    .iter()
    .any(|name| resolved(checker, &cv.func, &["sklearn", "model_selection", name]))
    .then_some(1)
}

fn pipeline(
    checker: &Checker<'_>,
    cv: &ExprCall,
    features: &Expr,
    encoder: &Expr,
    x: &str,
) -> Option<Fix> {
    let model = cv.arguments.find_argument_value("estimator", 0)?;
    if checker.semantic().matches_qualified_name(
        &cv.func,
        &["sklearn", "model_selection", "validation_curve"],
    ) || ["params", "fit_params"]
        .iter()
        .any(|key| cv.arguments.find_keyword(key).is_some())
        || (encoder.is_name_expr() && local_binding(checker, encoder)?.references().count() != 1)
        // The pipeline evaluates the encoder first. Never move a factory or property read.
        || !model.is_name_expr()
        || encoder.as_call_expr().is_some_and(|c| !has_only_literals(&c.arguments))
        || checker
            .indexer()
            .comment_ranges()
            .intersects(features.range())
    {
        return None;
    }
    let (name, import) = resolve_or_import(
        checker,
        ImportTarget::Member {
            module: "sklearn.pipeline",
            member: "make_pipeline",
        },
        cv.start(),
    )?;
    let pipe = format!(
        "{name}({}, {})",
        checker.slice(encoder),
        checker.slice(model)
    );
    Some(Fix::unsafe_edits(
        Edit::range_replacement(pipe, model.range()),
        [Edit::range_replacement(x.to_owned(), features.range())]
            .into_iter()
            .chain(import),
    ))
}
