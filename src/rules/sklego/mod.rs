pub mod add_lags_positive;
pub mod column_capper_fraction;
pub mod dataset_frame_and_xy;
pub mod debug_pipeline_default_log;
pub mod decay_on_shuffled_rows;
pub mod decay_without_sample_weight;
pub mod deprecated_in_sklego;
pub mod dict_mapper_not_int;
pub mod estimator_transformer_proba;
pub mod group_time_series_split_folds;
pub mod grouped_shrinkage_arguments;
pub mod interval_encoder_ignored_span;
pub mod log_step_extra_bare;
pub mod monotonic_spline_without_positive;
pub mod outlier_threshold;
pub mod pca_outlier_after_scaler;
pub mod regression_outlier_column_name;
pub mod removed_in_sklego;
pub mod scorer_called_as_metric;
pub mod selector_without_feature_names;
pub mod superseded_estimator;
pub mod thresholder_score;
pub mod unseeded_random_estimator;
pub mod zero_inflated_roles;
use ruff_diagnostics::Edit;
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Arguments, token::TokenKind};
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};
use ruff_python_semantic::Imported;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &interval_encoder_ignored_span::RULE,
    &add_lags_positive::RULE,
    &column_capper_fraction::RULE,
    &dataset_frame_and_xy::RULE,
    &debug_pipeline_default_log::RULE,
    &decay_on_shuffled_rows::RULE,
    &decay_without_sample_weight::RULE,
    &deprecated_in_sklego::RULE,
    &dict_mapper_not_int::RULE,
    &estimator_transformer_proba::RULE,
    &group_time_series_split_folds::RULE,
    &grouped_shrinkage_arguments::RULE,
    &log_step_extra_bare::RULE,
    &monotonic_spline_without_positive::RULE,
    &outlier_threshold::RULE,
    &pca_outlier_after_scaler::RULE,
    &regression_outlier_column_name::RULE,
    &removed_in_sklego::RULE,
    &scorer_called_as_metric::RULE,
    &selector_without_feature_names::RULE,
    &superseded_estimator::RULE,
    &thresholder_score::RULE,
    &unseeded_random_estimator::RULE,
    &zero_inflated_roles::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[
    (
        "sklego/deprecated-in-sklego",
        FixSafety::Unsafe,
        "The replacement names and arguments require newer scikit-lego releases, including ClusterFoldValidation (0.8.2), TypeSelector (0.9) and date_series (0.9.9).",
    ),
    (
        "sklego/removed-in-sklego",
        FixSafety::Unsafe,
        "`as_frame=` on dataset loaders requires scikit-lego 0.5.1+ and raises TypeError on older versions, so all fixes in this rule are unsafe.",
    ),
];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if checker.is_rule_enabled(&removed_in_sklego::RULE) {
        removed_in_sklego::check_import(checker, stmt);
    }
    if let Stmt::ImportFrom(import) = stmt
        && checker.is_rule_enabled(&deprecated_in_sklego::RULE)
    {
        deprecated_in_sklego::check_import(checker, import);
    }
}

#[inline]
pub fn check_expr<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    if checker.is_rule_enabled(&removed_in_sklego::RULE) {
        removed_in_sklego::check(checker, expr);
    }
    if checker.is_rule_enabled(&log_step_extra_bare::RULE) {
        log_step_extra_bare::check(checker, expr);
    }
    if checker.is_rule_enabled(&deprecated_in_sklego::RULE) {
        deprecated_in_sklego::check(checker, expr);
    }
}

#[inline]
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if let Expr::Attribute(method) = call.func.as_ref()
        && matches!(method.attr.as_str(), "set_output" | "get_feature_names_out")
        && checker.is_rule_enabled(&selector_without_feature_names::RULE)
    {
        selector_without_feature_names::check(checker, call, &method.value);
    }
    if checker.is_rule_enabled(&scorer_called_as_metric::RULE) {
        scorer_called_as_metric::check(checker, call);
    }
    let Some(name) = imported_name(checker, &call.func, "sklego") else {
        if checker.is_rule_enabled(&thresholder_score::RULE) {
            thresholder_score::check(checker, call);
        }
        if checker.is_rule_enabled(&decay_on_shuffled_rows::RULE)
            && imported_name(checker, &call.func, "sklearn") == Some("train_test_split")
        {
            decay_on_shuffled_rows::check(checker, call);
        }
        return;
    };
    match name {
        "IntervalEncoder" if checker.is_rule_enabled(&interval_encoder_ignored_span::RULE) => {
            interval_encoder_ignored_span::check(checker, call);
        }
        "add_lags" if checker.is_rule_enabled(&add_lags_positive::RULE) => {
            add_lags_positive::check(checker, call);
        }
        "ColumnCapper" if checker.is_rule_enabled(&column_capper_fraction::RULE) => {
            column_capper_fraction::check(checker, call);
        }
        "load_penguins" | "load_arrests" | "load_chicken" | "load_abalone" | "load_heroes"
        | "load_hearts"
            if checker.is_rule_enabled(&dataset_frame_and_xy::RULE) =>
        {
            dataset_frame_and_xy::check(checker, call, name);
        }
        "DebugPipeline" | "make_debug_pipeline"
            if checker.is_rule_enabled(&debug_pipeline_default_log::RULE) =>
        {
            debug_pipeline_default_log::check(checker, call);
        }
        "DecayEstimator" if checker.is_rule_enabled(&decay_without_sample_weight::RULE) => {
            decay_without_sample_weight::check(checker, call);
        }
        "DictMapper" if checker.is_rule_enabled(&dict_mapper_not_int::RULE) => {
            dict_mapper_not_int::check(checker, call);
        }
        "EstimatorTransformer" if checker.is_rule_enabled(&estimator_transformer_proba::RULE) => {
            estimator_transformer_proba::check(checker, call);
        }
        "GroupTimeSeriesSplit" if checker.is_rule_enabled(&group_time_series_split_folds::RULE) => {
            group_time_series_split_folds::check(checker, call);
        }
        "GroupedClassifier"
        | "GroupedPredictor"
        | "GroupedRegressor"
        | "HierarchicalPredictor"
        | "HierarchicalRegressor"
        | "HierarchicalClassifier"
            if checker.is_rule_enabled(&grouped_shrinkage_arguments::RULE) =>
        {
            grouped_shrinkage_arguments::check(checker, call, name);
        }
        "MonotonicSplineTransformer"
            if checker.is_rule_enabled(&monotonic_spline_without_positive::RULE) =>
        {
            monotonic_spline_without_positive::check(checker, call);
        }
        "PCAOutlierDetection" | "UMAPOutlierDetection" => {
            if checker.is_rule_enabled(&outlier_threshold::RULE) {
                outlier_threshold::check(checker, call, name);
            }
            if checker.is_rule_enabled(&pca_outlier_after_scaler::RULE) {
                pca_outlier_after_scaler::check(checker, call, name);
            }
        }
        "GMMOutlierDetector" | "BayesianGMMOutlierDetector"
            if checker.is_rule_enabled(&outlier_threshold::RULE) =>
        {
            outlier_threshold::check(checker, call, name);
        }
        "RegressionOutlierDetector"
            if checker.is_rule_enabled(&regression_outlier_column_name::RULE) =>
        {
            regression_outlier_column_name::check(checker, call);
        }
        "QuantileRegression"
        | "LADRegression"
        | "RepeatingBasisFunction"
        | "DemographicParityClassifier"
        | "EqualOpportunityClassifier"
        | "IdentityTransformer"
            if checker.is_rule_enabled(&superseded_estimator::RULE) =>
        {
            superseded_estimator::check(checker, call, name);
        }
        "RandomRegressor" | "RandomAdder"
            if checker.is_rule_enabled(&unseeded_random_estimator::RULE) =>
        {
            unseeded_random_estimator::check(checker, call, name);
        }
        "ZeroInflatedRegressor" if checker.is_rule_enabled(&zero_inflated_roles::RULE) => {
            zero_inflated_roles::check(checker, call);
        }
        _ => {}
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

fn imported_name<'a, 'ast: 'a>(
    checker: &Checker<'ast>,
    expr: &'a Expr,
    root: &str,
) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, root) {
        return None;
    }
    let qualified = checker.semantic().resolve_qualified_name(expr)?;
    match qualified.segments() {
        [module, .., name] if *module == root => Some(name),
        _ => None,
    }
}

fn append_keyword(checker: &Checker<'_>, args: &Arguments, keyword: &str) -> Option<Edit> {
    if matches!(args.args.as_ref(), [Expr::Generator(gen_expr)] if !gen_expr.parenthesized) {
        return None;
    }
    let last = checker
        .tokens()
        .in_range(args.range())
        .iter()
        .rev()
        .skip(1)
        .find(|token| !token.kind().is_trivia())?;
    let prefix = match last.kind() {
        TokenKind::Lpar => "",
        TokenKind::Comma => " ",
        _ => ", ",
    };
    Some(Edit::insertion(format!("{prefix}{keyword}"), last.end()))
}

fn model_name<'a, 'ast: 'a>(checker: &Checker<'ast>, call: &'a ExprCall) -> Option<&'a str> {
    imported_name(checker, &call.func, "sklearn")
        .or_else(|| imported_name(checker, &call.func, "sklego"))
}

fn is_pipeline(name: &str) -> bool {
    matches!(
        name,
        "make_pipeline" | "make_debug_pipeline" | "Pipeline" | "DebugPipeline"
    )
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

fn import_edit_fits(
    checker: &Checker<'_>,
    scope_id: ruff_python_semantic::ScopeId,
    at: ruff_text_size::TextSize,
    edit: &Edit,
) -> bool {
    !matches!(
        checker.semantic().scopes[scope_id].kind,
        ruff_python_semantic::ScopeKind::Module | ruff_python_semantic::ScopeKind::Class(_)
    ) || edit.start() <= at
}

// A conflicting, conditional, or late binding makes it unsafe to introduce a bare name.
fn needs_import_in_scope(
    checker: &Checker<'_>,
    scope_id: ruff_python_semantic::ScopeId,
    at: ruff_text_size::TextSize,
    module: &str,
    name: &str,
) -> Option<bool> {
    let semantic = checker.semantic();
    if semantic
        .scopes
        .ancestor_ids(scope_id)
        .any(|id| semantic.scopes[id].uses_star_imports())
    {
        return None;
    }
    let Some(id) = semantic
        .lookup_symbol_in_scope(name, scope_id, false)
        .binding_id()
    else {
        return Some(true);
    };
    let scope = semantic.binding(id).scope;
    let in_class_body = matches!(
        semantic.scopes[scope_id].kind,
        ruff_python_semantic::ScopeKind::Class(_)
    );
    let runs_later =
        |start: ruff_text_size::TextSize| (scope == scope_id || in_class_body) && start > at;
    semantic.scopes[scope]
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
        .then_some(false)
}

fn needs_import(
    checker: &Checker<'_>,
    at: ruff_text_size::TextSize,
    module: &str,
    name: &str,
) -> Option<bool> {
    needs_import_in_scope(checker, checker.semantic().scope_id, at, module, name)
}

fn positive_decimal(checker: &Checker<'_>, expr: &Expr) -> bool {
    expr.as_number_literal_expr()
        .is_some_and(|n| matches!(n.value, ruff_python_ast::Number::Int(_)))
        && !checker.slice(expr).starts_with('0')
        && checker.slice(expr).bytes().all(|b| b.is_ascii_digit())
}

// Pipeline steps can occur in a list of named tuples or as factory arguments.
fn pipeline_contains(
    checker: &Checker<'_>,
    mut predicate: impl FnMut(&ExprCall, &str) -> bool,
) -> bool {
    checker
        .semantic()
        .current_expressions()
        .skip(1)
        .any(|ancestor| {
            let Expr::Call(outer) = ancestor else {
                return false;
            };
            if !model_name(checker, outer).is_some_and(is_pipeline) {
                return false;
            }
            any_over_expr(ancestor, |expr| {
                let Expr::Call(step) = expr else { return false };
                model_name(checker, step).is_some_and(|name| predicate(step, name))
            })
        })
}

// Ruff's expression ranges exclude grouping parentheses. A value moved to a
// dictionary entry or a parameter default may require them again.
fn argument_text<'a>(checker: &Checker<'a>, value: &Expr) -> std::borrow::Cow<'a, str> {
    let text = checker.slice(value);
    if value.is_named_expr() || value.is_yield_expr() || value.is_yield_from_expr() {
        format!("({text})").into()
    } else {
        text.into()
    }
}

fn fit_receiver(expr: &Expr) -> Option<&Expr> {
    let method = expr.as_call_expr()?.func.as_attribute_expr()?;
    (method.attr.as_str() == "fit").then_some(&method.value)
}

fn has_unpacking(args: &Arguments) -> bool {
    args.args.iter().any(Expr::is_starred_expr) || args.keywords.iter().any(|kw| kw.arg.is_none())
}
