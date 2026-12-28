mod array_split_rolling_origin;
mod auc_from_labels;
mod column_transformer_removed;
mod cross_val_on_fitted_data;
mod cross_val_score_per_metric;
mod deprecated_in_sklearn;
mod deprecated_metric_api;
mod fit_before_split;
mod fit_on_test;
mod fit_params_keyword;
mod graphical_lasso_loop;
mod groups_ignored;
mod leave_one_out_score;
mod manual_accuracy;
mod manual_bootstrap_loop;
mod manual_cv_loop;
mod manual_importance_loop;
mod manual_precision;
mod manual_standardization;
mod metadata_routing;
mod metric_arguments_swapped;
mod missing_groups;
mod missing_random_state;
mod pandas_output_sparse;
mod pinball_linprog;
mod pipeline_fit_params;
mod pipeline_step_form;
mod predict_and_predict_proba;
mod predict_per_row;
mod prefit_before_cross_validation;
mod random_state_without_shuffle;
mod refit_per_n_estimators;
mod removed_in_sklearn;
mod removed_metric_api;
mod scaled_target_without_inverse;
mod scaler_fit_before_split;
mod score_after_predict;
mod score_on_training_rows;
mod stateful_function_transformer;
mod transformed_target_pair;
mod tsne_exact;
mod unknown_scoring_name;
mod vectorizer_fit_then_transform;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::parenthesized_range;
use ruff_python_ast::{
    ExceptHandler, Expr, ExprAttribute, ExprCall, Keyword, ModModule, Stmt, helpers::any_over_expr,
};
use ruff_python_semantic::Imported;
use ruff_text_size::{Ranged, TextRange};
use std::fmt::Write;

use crate::checker::Checker;
use crate::edits::{ensure_import, remove_keyword_argument};
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &array_split_rolling_origin::RULE,
    &auc_from_labels::RULE,
    &column_transformer_removed::RULE,
    &cross_val_on_fitted_data::RULE,
    &cross_val_score_per_metric::RULE,
    &deprecated_in_sklearn::RULE,
    &deprecated_metric_api::RULE,
    &fit_before_split::RULE,
    &fit_on_test::RULE,
    &fit_params_keyword::RULE,
    &graphical_lasso_loop::RULE,
    &groups_ignored::RULE,
    &leave_one_out_score::RULE,
    &manual_accuracy::RULE,
    &manual_bootstrap_loop::RULE,
    &manual_cv_loop::RULE,
    &manual_importance_loop::RULE,
    &manual_precision::RULE,
    &manual_standardization::RULE,
    &metadata_routing::RULE,
    &metric_arguments_swapped::RULE,
    &missing_groups::RULE,
    &missing_random_state::RULE,
    &pandas_output_sparse::RULE,
    &pinball_linprog::RULE,
    &pipeline_fit_params::RULE,
    &pipeline_step_form::RULE,
    &predict_and_predict_proba::RULE,
    &predict_per_row::RULE,
    &prefit_before_cross_validation::RULE,
    &random_state_without_shuffle::RULE,
    &refit_per_n_estimators::RULE,
    &removed_in_sklearn::RULE,
    &removed_metric_api::RULE,
    &scaled_target_without_inverse::RULE,
    &scaler_fit_before_split::RULE,
    &score_after_predict::RULE,
    &score_on_training_rows::RULE,
    &stateful_function_transformer::RULE,
    &transformed_target_pair::RULE,
    &tsne_exact::RULE,
    &unknown_scoring_name::RULE,
    &vectorizer_fit_then_transform::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[
    (
        "sklearn/manual-importance-loop",
        "The legacy structural plan requires choosing an estimator, scoring method and features.",
    ),
    (
        "sklearn/manual-cv-loop",
        "All variants provide only a legacy structural refactoring plan. There is no declarative edit.",
    ),
];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[
    (
        "sklearn/deprecated-in-sklearn",
        FixSafety::Mixed,
        "Replacements introduced in scikit-learn 1.8/1.9 (such as `C=np.inf`, `MDS(metric=/metric_mds=/init=)`, and integer `alphas=`) require newer releases and are unsafe; dropping default `SVC`/`NuSVC(probability=False)` remains safe.",
    ),
    (
        "sklearn/removed-metric-api",
        FixSafety::Mixed,
        "response_method and the ROC display keywords require scikit-learn 1.4 or 1.7. Only version-independent default removals are safe.",
    ),
    (
        "sklearn/removed-in-sklearn",
        FixSafety::Mixed,
        "Renamed keywords, integer alphas and C=np.inf require newer scikit-learn versions. Those edits are unsafe alongside version-independent safe edits.",
    ),
    (
        "sklearn/deprecated-metric-api",
        FixSafety::Unsafe,
        "The replacement metric and display keywords require scikit-learn 1.8 or 1.9. Older versions can reject them.",
    ),
];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if checker.is_rule_enabled(&scaled_target_without_inverse::RULE)
        && let Stmt::Assign(assignment) = stmt
    {
        scaled_target_without_inverse::check(checker, assignment);
    }

    if checker.is_rule_enabled(&refit_per_n_estimators::RULE)
        && checker.in_loop()
        && let Stmt::Assign(assignment) = stmt
    {
        refit_per_n_estimators::check(checker, assignment);
    }

    if checker.is_rule_enabled(&prefit_before_cross_validation::RULE)
        && let Stmt::Assign(assignment) = stmt
    {
        prefit_before_cross_validation::check(checker, assignment);
    }

    if checker.is_rule_enabled(&manual_importance_loop::RULE)
        && let Stmt::For(loop_) = stmt
    {
        manual_importance_loop::check(checker, loop_);
    }

    if checker.is_rule_enabled(&manual_cv_loop::RULE)
        && matches!(stmt, Stmt::For(_) | Stmt::While(_))
    {
        manual_cv_loop::check(checker, stmt);
    }

    if checker.is_rule_enabled(&manual_bootstrap_loop::RULE)
        && let Stmt::For(loop_) = stmt
    {
        manual_bootstrap_loop::check(checker, loop_);
    }

    if matches!(stmt, Stmt::Import(_) | Stmt::ImportFrom(_))
        && checker.is_rule_enabled(&removed_in_sklearn::RULE)
    {
        removed_in_sklearn::check_import(checker, stmt);
    }

    if let Stmt::ImportFrom(import) = stmt {
        if checker.is_rule_enabled(&deprecated_in_sklearn::RULE) {
            deprecated_in_sklearn::check_import(checker, import);
        }
        if checker.is_rule_enabled(&removed_metric_api::RULE) {
            removed_metric_api::check_import(checker, import);
        }
        if checker.is_rule_enabled(&deprecated_metric_api::RULE) {
            deprecated_metric_api::check_import(checker, import);
        }
    }
}

#[inline]
pub fn check_expr<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    if checker.is_rule_enabled(&removed_metric_api::RULE)
        && matches!(expr, Expr::Call(_) | Expr::Attribute(_))
    {
        removed_metric_api::check(checker, expr);
    }

    if let Expr::Dict(dict) = expr
        && checker.is_rule_enabled(&removed_in_sklearn::RULE)
    {
        removed_in_sklearn::check_grid(checker, dict);
    }

    if checker.is_rule_enabled(&manual_precision::RULE)
        && let Expr::BinOp(ratio) = expr
        && ratio.op == ruff_python_ast::Operator::Div
    {
        manual_precision::check(checker, ratio);
    }

    if checker.is_rule_enabled(&graphical_lasso_loop::RULE)
        && checker.in_loop()
        && let Expr::Subscript(sub) = expr
    {
        graphical_lasso_loop::check(checker, sub);
    }
}

#[inline]
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    check_metrics(checker, call);

    if checker.is_rule_enabled(&stateful_function_transformer::RULE) {
        stateful_function_transformer::check(checker, call);
    }

    if checker.is_rule_enabled(&transformed_target_pair::RULE) {
        transformed_target_pair::check(checker, call);
    }

    if checker.is_rule_enabled(&tsne_exact::RULE) {
        tsne_exact::check(checker, call);
    }

    if checker.is_rule_enabled(&deprecated_in_sklearn::RULE) {
        deprecated_in_sklearn::check_call(checker, call);
    }

    if checker.is_rule_enabled(&removed_in_sklearn::RULE) {
        removed_in_sklearn::check(checker, call);
    }

    if checker.is_rule_enabled(&random_state_without_shuffle::RULE)
        && call.arguments.find_keyword("random_state").is_some()
    {
        random_state_without_shuffle::check(checker, call);
    }

    if let Expr::Attribute(method) = &*call.func {
        check_estimator_method(checker, call, method);
    }

    if checker.is_rule_enabled(&pipeline_step_form::RULE) {
        pipeline_step_form::check(checker, call);
    }

    if checker.is_rule_enabled(&pinball_linprog::RULE)
        && call.arguments.find_keyword("bounds").is_some()
    {
        pinball_linprog::check(checker, call);
    }

    if checker.is_rule_enabled(&pandas_output_sparse::RULE) {
        pandas_output_sparse::check(checker, call);
    }

    if checker.is_rule_enabled(&missing_random_state::RULE) {
        missing_random_state::check(checker, call);
    }

    if checker.is_rule_enabled(&missing_groups::RULE) {
        missing_groups::check(checker, call);
    }

    if checker.is_rule_enabled(&metadata_routing::RULE) {
        metadata_routing::check(checker, call);
    }

    if checker.is_rule_enabled(&manual_standardization::RULE) {
        manual_standardization::check(checker, call);
    }

    if checker.is_rule_enabled(&leave_one_out_score::RULE) {
        leave_one_out_score::check(checker, call);
    }

    if checker.is_rule_enabled(&groups_ignored::RULE) {
        groups_ignored::check(checker, call);
    }

    if checker.is_rule_enabled(&fit_params_keyword::RULE) {
        fit_params_keyword::check(checker, call);
    }

    if checker.is_rule_enabled(&fit_before_split::RULE) {
        fit_before_split::check(checker, call);
    }

    if checker.is_rule_enabled(&cross_val_score_per_metric::RULE)
        && member(checker, &call.func, "model_selection") == Some("cross_val_score")
    {
        cross_val_score_per_metric::check(checker, call);
    }

    if checker.is_rule_enabled(&column_transformer_removed::RULE) {
        column_transformer_removed::check(checker, call);
    }

    if checker.is_rule_enabled(&array_split_rolling_origin::RULE)
        && matches!(&*call.func, Expr::Attribute(a) if a.attr.as_str() == "array_split")
    {
        array_split_rolling_origin::check(checker, call);
    }
}

fn check_metrics<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if checker.is_rule_enabled(&unknown_scoring_name::RULE) {
        unknown_scoring_name::check(checker, call);
    }

    if checker.is_rule_enabled(&score_on_training_rows::RULE) {
        score_on_training_rows::check(checker, call);
    }

    if checker.is_rule_enabled(&score_after_predict::RULE) && call.arguments.args.len() == 2 {
        score_after_predict::check(checker, call);
    }

    if checker.is_rule_enabled(&deprecated_metric_api::RULE) {
        deprecated_metric_api::check(checker, call);
    }

    if checker.is_rule_enabled(&metric_arguments_swapped::RULE) {
        metric_arguments_swapped::check(checker, call);
    }

    if checker.is_rule_enabled(&manual_accuracy::RULE) {
        manual_accuracy::check(checker, call);
    }

    if checker.is_rule_enabled(&auc_from_labels::RULE) {
        auc_from_labels::check(checker, call);
    }
}

fn check_estimator_method<'a>(
    checker: &mut Checker<'a>,
    call: &'a ExprCall,
    method: &'a ExprAttribute,
) {
    if checker.is_rule_enabled(&scaler_fit_before_split::RULE)
        && matches!(method.attr.as_str(), "fit" | "fit_transform")
    {
        scaler_fit_before_split::check(checker, call, method);
    }

    if checker.is_rule_enabled(&vectorizer_fit_then_transform::RULE)
        && matches!(method.attr.as_str(), "fit" | "transform")
    {
        vectorizer_fit_then_transform::check(checker, call, method);
    }

    if checker.is_rule_enabled(&predict_per_row::RULE)
        && matches!(
            method.attr.as_str(),
            "predict" | "predict_proba" | "predict_log_proba" | "decision_function"
        )
    {
        predict_per_row::check(checker, call);
    }

    if checker.is_rule_enabled(&predict_and_predict_proba::RULE)
        && method.attr.as_str() == "predict"
    {
        predict_and_predict_proba::check(checker, call);
    }

    if checker.is_rule_enabled(&pipeline_fit_params::RULE)
        && method.attr.as_str() == "fit"
        && !call.arguments.keywords.is_empty()
    {
        pipeline_fit_params::check(checker, call);
    }

    if checker.is_rule_enabled(&fit_on_test::RULE)
        && matches!(
            method.attr.as_str(),
            "fit" | "partial_fit" | "fit_transform"
        )
    {
        fit_on_test::check(checker, call, method);
    }

    if checker.is_rule_enabled(&cross_val_on_fitted_data::RULE)
        && matches!(method.attr.as_str(), "fit_transform" | "fit_resample")
    {
        cross_val_on_fitted_data::check(checker, call, method);
    }
}

#[inline]
pub fn check_attribute<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
    if checker.is_rule_enabled(&deprecated_in_sklearn::RULE) {
        deprecated_in_sklearn::check_attribute(checker, attr);
    }
}

fn member<'a, 'src: 'a>(checker: &Checker<'src>, expr: &'a Expr, module: &str) -> Option<&'a str> {
    let name = checker.semantic().resolve_qualified_name(expr)?;
    let ["sklearn", submodule, symbol] = name.segments() else {
        return None;
    };
    (*submodule == module && checker.resolves_unambiguously_to_module(expr, "sklearn"))
        .then_some(*symbol)
}

fn following<'a>(checker: &Checker<'a>) -> &'a [Stmt] {
    enclosing_suite(checker).map_or(&[], |s| s.next_siblings())
}

fn enclosing_suite<'a>(
    checker: &Checker<'a>,
) -> Option<ruff_python_ast::traversal::EnclosingSuite<'a>> {
    use ruff_python_ast::traversal::{self, EnclosingSuite};
    let stmt = checker.semantic().current_statement();
    match checker.semantic().current_statement_parent() {
        Some(parent) => traversal::suite(stmt, parent),
        None => EnclosingSuite::new(checker.module_body(), stmt.into()),
    }
}

fn supervised_step(checker: &Checker<'_>, step: &Expr) -> bool {
    let text = checker.slice(step).to_ascii_lowercase();
    text != "le"
        && ![
            "label",
            "scal",
            "standard",
            "minmax",
            "norm",
            "imput",
            "pca",
            "svd",
            "poly",
            "vectori",
            "tfidf",
            "preprocess",
            "pipe",
            "column",
        ]
        .iter()
        .any(|name| text.contains(name))
}

fn target_name(name: &str) -> bool {
    matches!(
        name.split('_').next(),
        Some("y" | "Y" | "target" | "targets" | "label" | "labels")
    )
}

fn under_sampler<'a>(checker: &Checker<'a>, step: &'a Expr) -> bool {
    let excluded = |expr: &Expr| {
        let Expr::Call(call) = expr else { return false };
        let name = match &*call.func {
            Expr::Name(n) => n.id.as_str(),
            Expr::Attribute(a) => a.attr.as_str(),
            _ => return false,
        };
        matches!(name, "RandomUnderSampler" | "NearMiss" | "TomekLinks")
    };
    matches!(step,Expr::Name(n) if n.id=="rus")
        || excluded(step)
        || checker.all_assignments_match(step, excluded)
}

fn single_use(checker: &Checker<'_>, name: &str) -> bool {
    let semantic = checker.semantic();
    semantic.lookup_symbol(name).binding_id().is_some_and(|id| {
        let binding = semantic.binding(id);
        binding.references.len() == 1 && semantic.scopes[binding.scope].get_all(name).count() == 1
    })
}

fn is_unconditional_in_scope(
    checker: &Checker<'_>,
    scope: ruff_python_semantic::ScopeId,
    stmt: &Stmt,
) -> bool {
    match &checker.semantic().scopes[scope].kind {
        ruff_python_semantic::ScopeKind::Module => checker
            .module_body()
            .iter()
            .any(|s| s.range() == stmt.range()),
        ruff_python_semantic::ScopeKind::Function(f) => {
            f.body.iter().any(|s| s.range() == stmt.range())
        }
        ruff_python_semantic::ScopeKind::Class(c) => {
            c.body.iter().any(|s| s.range() == stmt.range())
        }
        _ => false,
    }
}

fn import_member(
    checker: &Checker<'_>,
    module: &str,
    name: &str,
    at: ruff_text_size::TextSize,
) -> Option<std::option::IntoIter<ruff_diagnostics::Edit>> {
    let semantic = checker.semantic();
    if semantic
        .current_scopes()
        .any(ruff_python_semantic::Scope::uses_star_imports)
    {
        return None;
    }
    let in_eager_scope = matches!(
        semantic.current_scope().kind,
        ruff_python_semantic::ScopeKind::Module | ruff_python_semantic::ScopeKind::Class(_)
    );
    let in_class_body = matches!(
        semantic.current_scope().kind,
        ruff_python_semantic::ScopeKind::Class(_)
    );
    if let Some(id) = semantic.lookup_symbol(name).binding_id() {
        let scope = semantic.binding(id).scope;
        let runs_later = |start: ruff_text_size::TextSize| {
            (scope == semantic.scope_id || in_class_body) && start > at
        };
        return semantic.scopes[scope]
            .get_all(name)
            .all(|id| {
                let binding = semantic.binding(id);
                semantic.rebinding_scopes(id).is_none()
                    && !runs_later(binding.start())
                    && binding
                        .statement(semantic)
                        .is_some_and(|stmt| is_unconditional_in_scope(checker, scope, stmt))
                    && binding.as_any_import().is_some_and(|import| {
                        import
                            .qualified_name()
                            .segments()
                            .iter()
                            .copied()
                            .eq(module.split('.').chain([name]))
                    })
            })
            .then_some(None.into_iter());
    }
    let edit = crate::edits::ensure_from_import(checker, module, name);
    if in_eager_scope && edit.as_ref().is_some_and(|e| e.start() > at) {
        return None;
    }
    Some(edit.into_iter())
}

fn has_unpacking(call: &ExprCall) -> bool {
    call.arguments.keywords.iter().any(|k| k.arg.is_none())
}

fn has_trivia(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let args = &call.arguments;
    checker.indexer().comment_ranges().intersects(args.range())
        || checker
            .indexer()
            .continuation_line_starts()
            .iter()
            .any(|&start| {
                start < args.end()
                    && checker.locator().line_index(start)
                        >= checker.locator().line_index(args.start())
            })
}

fn supervised_transform(checker: &Checker<'_>, step: &Expr, fit: &ExprCall) -> bool {
    matches!(&*fit.arguments.args,[_,y] if !y.is_none_literal_expr())
        && fit.arguments.keywords.is_empty()
        && supervised_step(checker, step)
        && !matches!(step,Expr::Call(c) if matches!(&*c.func,Expr::Name(n) if n.id=="TargetEncoder"))
}

fn same(a: &Expr, b: &Expr) -> bool {
    use ruff_python_ast::comparable::ComparableExpr;
    ComparableExpr::from(a) == ComparableExpr::from(b)
}

fn full_slice(expr: &Expr) -> bool {
    matches!(expr,Expr::Slice(s) if s.lower.is_none() && s.upper.is_none() && s.step.is_none())
}

fn numpy_call(checker: &Checker<'_>, call: &ExprCall, name: &str) -> bool {
    checker
        .semantic()
        .matches_qualified_name(&call.func, &["numpy", name])
        && checker.resolves_unambiguously_to_module(&call.func, "numpy")
}

fn cv_function(checker: &Checker<'_>, call: &ExprCall) -> bool {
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
    matches!(
        member(checker, &call.func, "model_selection"),
        Some(
            "GridSearchCV" | "RandomizedSearchCV" | "HalvingGridSearchCV" | "HalvingRandomSearchCV"
        )
    )
}

fn origin<'a>(checker: &Checker<'a>, expr: &'a Expr, pred: impl Fn(&'a Expr) -> bool) -> bool {
    pred(expr) || checker.all_assignments_match(expr, pred)
}

fn single_arg(call: &ExprCall) -> Option<&Expr> {
    let [arg] = &*call.arguments.args else {
        return None;
    };
    call.arguments.keywords.is_empty().then_some(arg)
}

fn equality(expr: &Expr) -> Option<(&Expr, &Expr)> {
    let compare = expr.as_compare_expr()?;
    let [left, right] = &*compare.operands else {
        return None;
    };
    matches!(&*compare.ops, [ruff_python_ast::CmpOp::Eq]).then_some((left, right))
}

fn method(call: &ExprCall) -> Option<&str> {
    Some(call.func.as_attribute_expr()?.attr.as_str())
}

fn called(call: &ExprCall) -> Option<&str> {
    match &*call.func {
        Expr::Name(n) => Some(&n.id),
        _ => method(call),
    }
}

fn any_arg(call: &ExprCall, mut pred: impl FnMut(&Expr) -> bool) -> bool {
    call.arguments
        .args
        .iter()
        .chain(call.arguments.keywords.iter().map(|k| &k.value))
        .any(|arg| ruff_python_ast::helpers::any_over_expr(arg, &mut pred))
}

fn indexed_by(expr: &Expr, name: &str) -> bool {
    let Expr::Subscript(sub) = expr else {
        return false;
    };
    ruff_python_ast::helpers::any_over_expr(
        &sub.slice,
        |e| matches!(e, Expr::Name(n) if n.id == name),
    )
}

fn has_call(body: &[Stmt], pred: impl Fn(&ExprCall) -> bool) -> bool {
    ruff_python_ast::helpers::any_over_body(body, |e| matches!(e,Expr::Call(c) if pred(c)))
}

fn evaluates(c: &ExprCall) -> bool {
    matches!(
        method(c),
        Some("predict" | "predict_proba" | "decision_function" | "score")
    )
}

fn group_splitter(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::Call(call) = expr else { return false };
    matches!(
        member(checker, &call.func, "model_selection"),
        Some(
            "GroupKFold"
                | "StratifiedGroupKFold"
                | "GroupShuffleSplit"
                | "LeaveOneGroupOut"
                | "LeavePGroupsOut"
        )
    )
}

fn routed_file(checker: &Checker<'_>) -> bool {
    has_call(checker.module_body(), |c| {
        c.arguments
            .find_keyword("enable_metadata_routing")
            .is_some_and(|k| !matches!(&k.value,Expr::BooleanLiteral(b) if !b.value))
    })
}

fn imports_module(checker: &Checker<'_>, root: &str, module: &str) -> bool {
    checker.semantic().bindings.iter().any(|binding| {
        binding.as_any_import().is_some_and(|import| {
            import
                .qualified_name()
                .segments()
                .starts_with(&[root, module])
        })
    })
}

fn string(kw: &Keyword) -> Option<&str> {
    Some(kw.value.as_string_literal_expr()?.value.to_str())
}

fn remove(checker: &Checker<'_>, call: &ExprCall, kw: &Keyword) -> Option<Edit> {
    remove_keyword_argument(&call.arguments, kw, checker.tokens(), checker.source())
}

fn compatibility(checker: &Checker<'_>, exceptions: &[&str], bare: bool) -> bool {
    checker
        .semantic()
        .current_statements()
        .any(|stmt| match stmt {
            Stmt::Try(t) => t.handlers.iter().any(|handler| {
                let ExceptHandler::ExceptHandler(h) = handler;
                h.type_.as_deref().map_or(bare, |ty| {
                    any_over_expr(ty, |expr| {
                        crate::rules::arch::last_identifier(expr)
                            .is_some_and(|name| exceptions.contains(&name))
                    })
                })
            }),
            Stmt::If(i) => ["__version__", "parse_version", "sklearn_version", "SKLEARN"]
                .iter()
                .any(|needle| checker.slice(&*i.test).contains(needle)),
            _ => false,
        })
}

fn no_penalty(checker: &Checker<'_>, kw: &Keyword) -> Option<Fix> {
    let semantic = checker.semantic();
    if semantic
        .current_scopes()
        .any(ruff_python_semantic::Scope::uses_star_imports)
    {
        return None;
    }
    let at = kw.start();
    let in_eager_scope = matches!(
        semantic.current_scope().kind,
        ruff_python_semantic::ScopeKind::Module | ruff_python_semantic::ScopeKind::Class(_)
    );
    let in_class_body = matches!(
        semantic.current_scope().kind,
        ruff_python_semantic::ScopeKind::Class(_)
    );
    let import = if let Some(id) = semantic.lookup_symbol("np").binding_id() {
        let scope = semantic.binding(id).scope;
        let runs_later = |start: ruff_text_size::TextSize| {
            (scope == semantic.scope_id || in_class_body) && start > at
        };
        let valid = semantic.scopes[scope].get_all("np").all(|id| {
            let binding = semantic.binding(id);
            semantic.rebinding_scopes(id).is_none()
                && !runs_later(binding.start())
                && binding
                    .statement(semantic)
                    .is_some_and(|stmt| is_unconditional_in_scope(checker, scope, stmt))
                && binding
                    .as_any_import()
                    .is_some_and(|import| import.qualified_name().segments() == ["numpy"])
        });
        if !valid {
            return None;
        }
        None
    } else {
        let edit = ensure_import(checker, "numpy", Some("np"));
        if in_eager_scope && edit.as_ref().is_some_and(|e| e.start() > at) {
            return None;
        }
        edit
    };
    Some(Fix::unsafe_edits(
        Edit::range_replacement("C=np.inf".into(), kw.range()),
        import,
    ))
}

fn rename(call: &ExprCall, kw: &Keyword, name: &str) -> Option<Fix> {
    if call.arguments.find_keyword(name).is_some() {
        return None;
    }
    Some(Fix::unsafe_edit(Edit::range_replacement(
        name.into(),
        kw.arg.as_ref()?.range(),
    )))
}

fn plot_arg(kw: &Keyword) -> bool {
    !matches!(
        kw.arg.as_deref(),
        None | Some(
            "estimator"
                | "X"
                | "y"
                | "y_true"
                | "y_score"
                | "y_pred"
                | "sample_weight"
                | "drop_intermediate"
                | "response_method"
                | "pos_label"
                | "name"
                | "ax"
                | "curve_kwargs"
                | "plot_chance_level"
                | "chance_level_kw"
                | "despine"
        )
    )
}

fn curve_kwargs(
    checker: &Checker<'_>,
    call: &ExprCall,
    plot_arg: fn(&Keyword) -> bool,
) -> Option<Fix> {
    let args = &call.arguments;
    if has_unpacking(call)
        || args.find_keyword("curve_kwargs").is_some()
        || has_trivia(checker, call)
    {
        return None;
    }
    let first = args.keywords.iter().find(|kw| plot_arg(kw))?;
    let last = args.keywords.last()?;
    if args.args.iter().any(|arg| arg.start() > first.start()) {
        return None;
    }
    let mut kept = String::new();
    let mut moved = String::new();
    for kw in args.keywords.iter().filter(|k| k.start() >= first.start()) {
        if plot_arg(kw) {
            if !moved.is_empty() {
                moved.push_str(", ");
            }
            let range = parenthesized_range((&kw.value).into(), kw.into(), checker.tokens())
                .unwrap_or_else(|| kw.value.range());
            write!(moved, "\"{}\": {}", kw.arg.as_ref()?, checker.slice(range)).ok()?;
        } else {
            write!(kept, "{}, ", checker.slice(kw)).ok()?;
        }
    }
    write!(kept, "curve_kwargs={{{moved}}}").ok()?;
    Some(Fix::unsafe_edit(Edit::range_replacement(
        kept,
        TextRange::new(first.start(), last.end()),
    )))
}
