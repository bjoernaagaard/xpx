use super::{
    following, import_member, member, single_use, supervised_step, target_name, under_sampler,
};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, Stmt, helpers::any_over_body};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/cross-val-on-fitted-data",
    name: "cross-val-on-fitted-data",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Fit supervised transforms and resamplers inside each validation fold.",
};

const TRANSFORM: &str = "The transformer learned from validation labels. Put it and the estimator in a pipeline so each fold fits its own transformer.";
const RESAMPLE: &str = "Resampling before validation leaks copies or neighbours into training folds. Put the resampler and estimator in an imblearn pipeline.";

fn validation(checker: &Checker<'_>, call: &ExprCall) -> bool {
    matches!(
        member(checker, &call.func, "model_selection"),
        Some(
            "cross_val_score"
                | "cross_validate"
                | "cross_val_predict"
                | "learning_curve"
                | "validation_curve"
                | "permutation_test_score"
        )
    )
}

fn search(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let Expr::Attribute(method) = &*call.func else {
        return false;
    };
    let Expr::Name(name) = &*method.value else {
        return false;
    };
    if method.attr.as_str() != "fit" {
        return false;
    }
    let semantic = checker.semantic();
    let Some(id) = semantic.only_binding(name) else {
        return false;
    };
    let Some(Stmt::Assign(a)) = semantic.binding(id).statement(semantic) else {
        return false;
    };
    matches!(&*a.value,Expr::Call(ctor) if matches!(member(checker,&ctor.func,"model_selection"),Some("GridSearchCV"|"RandomizedSearchCV"|"HalvingGridSearchCV"|"HalvingRandomSearchCV")))
}

pub fn check<'a>(checker: &mut Checker<'a>, fit: &'a ExprCall, method: &'a ExprAttribute) {
    let step = &*method.value;
    let sampling = method.attr.as_str() == "fit_resample";
    if sampling {
        if under_sampler(checker, step) {
            return;
        }
    } else {
        if !matches!(&*fit.arguments.args,[_,y] if !y.is_none_literal_expr())
            || !fit.arguments.keywords.is_empty()
            || !supervised_step(checker, step)
            || checker.slice(step).starts_with("TargetEncoder(")
        {
            return;
        }
        if let Some(Expr::Call(cv)) = checker.semantic().current_expression_parent()
            && cv
                .arguments
                .find_positional(1)
                .is_some_and(|x| x.range() == fit.range())
            && validation(checker, cv)
        {
            let fix = pipeline(checker, cv, fit, method, None);
            checker.report_full(&RULE, RULE.severity, cv.range(), TRANSFORM, fix);
            return;
        }
    }
    let Stmt::Assign(a) = checker.semantic().current_statement() else {
        return;
    };
    if a.value.range() != fit.range() {
        return;
    }
    let var = match a.targets.as_slice() {
        [Expr::Name(n)] if !sampling && !target_name(&n.id) => n,
        [Expr::Tuple(pair)] if sampling => {
            let [Expr::Name(n), _] = pair.elts.as_slice() else {
                return;
            };
            n
        }
        _ => return,
    };
    let later = following(checker);
    let used = |x: Option<&Expr>| matches!(x,Some(Expr::Name(n)) if n.id==var.id);
    let message = if sampling { RESAMPLE } else { TRANSFORM };
    if any_over_body(
        later,
        |e| matches!(e,Expr::Call(c) if used(c.arguments.find_positional(1)) && validation(checker,c)),
    ) {
        let fix = later.first().and_then(|next| {
            let cv = match next {
                Stmt::Assign(a) => a.value.as_call_expr()?,
                Stmt::Expr(e) => e.value.as_call_expr()?,
                _ => return None,
            };
            if !used(cv.arguments.find_positional(1))
                || !validation(checker, cv)
                || !single_use(checker, &var.id)
            {
                return None;
            }
            pipeline(checker, cv, fit, method, Some(a))
        });
        checker.report_full(&RULE, RULE.severity, a.range(), message, fix);
    }
    if any_over_body(
        later,
        |e| matches!(e,Expr::Call(c) if used(c.arguments.find_positional(0)) && search(checker,c)),
    ) {
        checker.report(
            &RULE,
            a.range(),
            format!("The search reports an inflated best_score_. {message}"),
        );
    }
}

fn pipeline(
    checker: &Checker<'_>,
    cv: &ExprCall,
    fit: &ExprCall,
    method: &ExprAttribute,
    assignment: Option<&ruff_python_ast::StmtAssign>,
) -> Option<Fix> {
    let [x, y] = &*fit.arguments.args else {
        return None;
    };
    let model = cv.arguments.find_positional(0)?;
    let features = cv.arguments.find_positional(1)?;
    if !x.is_name_expr()
        || !y.is_name_expr()
        || !fit.arguments.keywords.is_empty()
        || !matches!(model, Expr::Name(_) | Expr::Call(_) | Expr::Attribute(_))
        || checker.indexer().comment_ranges().intersects(fit.range())
    {
        return None;
    }
    let sampling = method.attr.as_str() == "fit_resample";
    let module = if sampling {
        "imblearn.pipeline"
    } else {
        "sklearn.pipeline"
    };
    let import = import_member(checker, module, "make_pipeline")?;
    let pipe = format!(
        "make_pipeline({}, {})",
        checker.slice(&*method.value),
        checker.slice(model)
    );
    let mut edits = vec![Edit::range_replacement(
        checker.slice(x).into(),
        features.range(),
    )];
    let estimator = if let Some(a) = assignment {
        if !checker.semantic().is_available("pipeline")
            || checker.indexer().comment_ranges().intersects(a.range())
        {
            return None;
        }
        if sampling {
            let labels = a
                .targets
                .first()?
                .as_tuple_expr()?
                .elts
                .get(1)?
                .as_name_expr()?;
            let actual = cv.arguments.find_positional(2)?.as_name_expr()?;
            if labels.id != actual.id || !single_use(checker, &labels.id) {
                return None;
            }
            edits.push(Edit::range_replacement(
                checker.slice(y).into(),
                actual.range(),
            ));
        } else if cv
            .arguments
            .find_positional(2)
            .is_some_and(|target| checker.slice(target) != checker.slice(y))
        {
            return None;
        }
        edits.push(Edit::range_replacement(
            format!("pipeline = {pipe}"),
            a.range(),
        ));
        "pipeline".into()
    } else {
        pipe
    };
    edits.extend(import);
    Some(Fix::unsafe_edits(
        Edit::range_replacement(estimator, model.range()),
        edits,
    ))
}
