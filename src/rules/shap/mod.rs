mod beeswarm_ax_with_plot_size;
mod explainer_background_from_test;
mod kernel_explainer_l1_reg_auto;
mod legacy_bar_plot;
mod linear_explainer_deprecated_perturbation;
mod linear_explainer_removed_feature_dependence;
mod plot_raw_shap_values;
mod tree_explainer_deprecated_approximate;
mod tree_explainer_interventional_without_data;
mod tree_explainer_path_dependent_model_output;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::token::parenthesized_range;
use ruff_python_ast::{Arguments, Expr, ExprAttribute, ExprCall, Keyword, ModModule, Stmt};
use ruff_python_semantic::{BindingKind, Imported, Scope, ScopeId, ScopeKind};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::{ensure_import, remove_keyword_argument};
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &beeswarm_ax_with_plot_size::RULE,
    &explainer_background_from_test::RULE,
    &kernel_explainer_l1_reg_auto::RULE,
    &legacy_bar_plot::RULE,
    &linear_explainer_deprecated_perturbation::RULE,
    &linear_explainer_removed_feature_dependence::RULE,
    &plot_raw_shap_values::RULE,
    &tree_explainer_deprecated_approximate::RULE,
    &tree_explainer_interventional_without_data::RULE,
    &tree_explainer_path_dependent_model_output::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if is_shap_values_call(call) && checker.is_rule_enabled(&kernel_explainer_l1_reg_auto::RULE) {
        kernel_explainer_l1_reg_auto::check(checker, call);
    }
    let Some(member) = shap_member(checker, &call.func) else {
        return;
    };
    if member == "beeswarm" && checker.is_rule_enabled(&beeswarm_ax_with_plot_size::RULE) {
        beeswarm_ax_with_plot_size::check(checker, call);
    }
    if matches!(member, "beeswarm" | "waterfall" | "waterfall_plot")
        && checker.is_rule_enabled(&plot_raw_shap_values::RULE)
    {
        plot_raw_shap_values::check(checker, call);
    }
    if member == "bar_plot" && checker.is_rule_enabled(&legacy_bar_plot::RULE) {
        legacy_bar_plot::check(checker, call);
    }
    if matches!(
        member,
        "Explainer"
            | "KernelExplainer"
            | "LinearExplainer"
            | "PermutationExplainer"
            | "TreeExplainer"
    ) && checker.is_rule_enabled(&explainer_background_from_test::RULE)
    {
        explainer_background_from_test::check(checker, call);
    }
    if member == "LinearExplainer" {
        if checker.is_rule_enabled(&linear_explainer_deprecated_perturbation::RULE) {
            linear_explainer_deprecated_perturbation::check(checker, call);
        }
        if checker.is_rule_enabled(&linear_explainer_removed_feature_dependence::RULE) {
            linear_explainer_removed_feature_dependence::check(checker, call);
        }
    }
    if member == "TreeExplainer" {
        if checker.is_rule_enabled(&tree_explainer_deprecated_approximate::RULE) {
            tree_explainer_deprecated_approximate::check(checker, call);
        }
        if checker.is_rule_enabled(&tree_explainer_interventional_without_data::RULE) {
            tree_explainer_interventional_without_data::check(checker, call);
        }
        if checker.is_rule_enabled(&tree_explainer_path_dependent_model_output::RULE) {
            tree_explainer_path_dependent_model_output::check(checker, call);
        }
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

/// The final name of the `shap` symbol that `expr` refers to, such as `TreeExplainer`.
fn shap_member<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "shap") {
        return None;
    }
    let name = checker.semantic().resolve_qualified_name(expr)?;
    match name.segments() {
        ["shap", .., member] => Some(member),
        _ => None,
    }
}

/// Any `<receiver>.shap_values(...)` call. The type of the receiver is unknown.
fn is_shap_values_call(call: &ExprCall) -> bool {
    matches!(&*call.func, Expr::Attribute(attr) if attr.attr.as_str() == "shap_values")
}

fn is_string(expr: &Expr, expected: &str) -> bool {
    matches!(expr, Expr::StringLiteral(literal) if literal.value.to_str() == expected)
}

/// Returns `true` for `TreeExplainer` arguments that certainly give no background `data`.
fn lacks_background(arguments: &Arguments) -> bool {
    if let Some(data) = arguments.find_keyword("data") {
        return data.value.is_none_literal_expr();
    }
    arguments.args.len() < 2
        && !arguments.args.iter().any(Expr::is_starred_expr)
        && arguments
            .keywords
            .iter()
            .all(|keyword| keyword.arg.is_some())
}

/// Replace the value of `keyword`, unless that drops a comment or injects quotes into an f-string.
fn replace_keyword_value(checker: &Checker<'_>, keyword: &Keyword, value: &str) -> Option<Fix> {
    let range = keyword.value.range();
    let in_f_string = value.contains(['"', '\''])
        && checker
            .semantic()
            .current_expressions()
            .any(Expr::is_f_string_expr);
    (!in_f_string && !checker.indexer().comment_ranges().intersects(range))
        .then(|| Fix::unsafe_edit(Edit::range_replacement(value.to_owned(), range)))
}

/// Remove `keyword` from a `LinearExplainer` call and pass its meaning on as an explicit masker.
///
/// `masker` is the `shap.maskers` class for the background data, or `None` if the value of
/// `keyword` does not decide it.
fn explicit_masker_fix<'a>(
    checker: &Checker<'a>,
    call: &'a ExprCall,
    keyword: &Keyword,
    masker: Option<&str>,
) -> Option<Fix> {
    let arguments = &call.arguments;
    let (background, parent) = match arguments.find_keyword("masker") {
        Some(keyword) => (&keyword.value, keyword.into()),
        None if arguments.args.iter().any(Expr::is_starred_expr) => return None,
        None => (arguments.args.get(1)?, arguments.into()),
    };
    let removal = remove_keyword_argument(arguments, keyword, checker.tokens(), checker.source())?;
    if is_masker(checker, background) {
        return Some(Fix::unsafe_edit(removal));
    }
    // LinearExplainer accepts a `(mean, cov)` tuple, but the masker classes do not.
    if background.is_tuple_expr() {
        return None;
    }
    let masker = masker?;
    let (shap, import) = shap_namespace(checker, call)?;
    let range = parenthesized_range(background.into(), parent, checker.tokens())
        .unwrap_or_else(|| background.range());
    let wrap = [
        Edit::insertion(format!("{shap}.maskers.{masker}("), range.start()),
        Edit::insertion(")".to_owned(), range.end()),
    ];
    Some(Fix::unsafe_edits(removal, wrap.into_iter().chain(import)))
}

fn is_masker<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    mentions_masker(checker, expr)
        || checker.all_assignments_match(expr, |value| mentions_masker(checker, value))
}

/// The spec takes any argument with a `maskers.<name>` part as an explicit masker.
fn mentions_masker(checker: &Checker<'_>, expr: &Expr) -> bool {
    any_over_expr(expr, |part| {
        let module = match part {
            Expr::Attribute(attr) => match &*attr.value {
                Expr::Attribute(module) => module.attr.as_str(),
                Expr::Name(module) => module.id.as_str(),
                _ => return false,
            },
            Expr::Name(_) => "",
            _ => return false,
        };
        module.ends_with("maskers")
            || (checker.resolves_unambiguously_to_module(part, "shap")
                && checker
                    .semantic()
                    .resolve_qualified_name(part)
                    .is_some_and(|name| matches!(name.segments(), ["shap", "maskers", _, ..])))
    })
}

fn is_unconditional_in_scope(checker: &Checker<'_>, scope: ScopeId, stmt: &Stmt) -> bool {
    match &checker.semantic().scopes[scope].kind {
        ScopeKind::Module => checker
            .module_body()
            .iter()
            .any(|s| s.range() == stmt.range()),
        ScopeKind::Function(f) => f.body.iter().any(|s| s.range() == stmt.range()),
        ScopeKind::Class(c) => c.body.iter().any(|s| s.range() == stmt.range()),
        _ => false,
    }
}

/// Name the `shap` module at `call`, with the edit that imports it if the file does not.
///
/// Returns `None` if `shap` has another meaning there.
fn shap_namespace<'a>(
    checker: &Checker<'a>,
    call: &'a ExprCall,
) -> Option<(&'a str, Option<Edit>)> {
    let semantic = checker.semantic();
    if let Expr::Attribute(attr) = &*call.func
        && semantic
            .resolve_qualified_name(&attr.value)
            .is_some_and(|name| name.segments() == ["shap"])
    {
        return Some((checker.slice(&*attr.value), None));
    }
    if semantic.current_scopes().any(Scope::uses_star_imports) {
        return None;
    }
    let Some(id) = semantic.lookup_symbol("shap").binding_id() else {
        return Some(("shap", ensure_import(checker, "shap", None)));
    };
    let scope = semantic.binding(id).scope;
    let in_class_body = matches!(semantic.current_scope().kind, ScopeKind::Class(_));
    let runs_later = |start| (scope == semantic.scope_id || in_class_body) && start > call.start();
    let valid = semantic.scopes[scope].get_all("shap").all(|id| {
        let binding = semantic.binding(id);
        let is_module = match &binding.kind {
            BindingKind::Import(import) => import.qualified_name().segments() == ["shap"],
            BindingKind::SubmoduleImport(_) => true,
            _ => false,
        };
        is_module
            && semantic.rebinding_scopes(id).is_none()
            && !runs_later(binding.start())
            && binding
                .statement(semantic)
                .is_some_and(|stmt| is_unconditional_in_scope(checker, scope, stmt))
    });
    valid.then_some(("shap", None))
}
