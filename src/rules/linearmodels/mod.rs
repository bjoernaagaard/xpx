pub mod absorb_not_categorical;
pub mod clustered_without_clusters;
pub mod cov_option_without_cov_type;
pub mod deprecated_in_linearmodels;
pub mod effects_keyword_with_formula;
pub mod effects_outside_panel_ols;
pub mod first_difference_constant;
pub mod formula_power_term;
pub mod formula_without_constant;
pub mod invalid_compare_precision;
pub mod iv_arguments_swapped;
pub mod iv_missing_arguments;
pub mod iv_without_exog;
pub mod kernel_default_bandwidth;
pub mod manual_two_stage;
pub mod panel_default_covariance;
pub mod panel_ols_without_effects;
pub mod removed_in_linearmodels;
pub mod statsmodels_result_name;
pub mod time_before_entity_index;
pub mod too_many_effects;
pub mod unknown_cov_type;
pub mod use_lsdv;
pub mod weights_column_name;

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};
use crate::rules::arch::{self, has_keyword_unpacking, keyword_value, last_identifier};
use ruff_diagnostics::Edit;
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Arguments, Expr, ExprAttribute, ExprCall, ModModule, Stmt, StringFlags};
use ruff_text_size::{Ranged, TextRange};

pub const RULES: &[&RuleMeta] = &[
    &absorb_not_categorical::RULE,
    &clustered_without_clusters::RULE,
    &cov_option_without_cov_type::RULE,
    &deprecated_in_linearmodels::RULE,
    &effects_keyword_with_formula::RULE,
    &effects_outside_panel_ols::RULE,
    &first_difference_constant::RULE,
    &formula_power_term::RULE,
    &formula_without_constant::RULE,
    &invalid_compare_precision::RULE,
    &iv_arguments_swapped::RULE,
    &iv_missing_arguments::RULE,
    &iv_without_exog::RULE,
    &kernel_default_bandwidth::RULE,
    &manual_two_stage::RULE,
    &panel_default_covariance::RULE,
    &panel_ols_without_effects::RULE,
    &removed_in_linearmodels::RULE,
    &statsmodels_result_name::RULE,
    &time_before_entity_index::RULE,
    &too_many_effects::RULE,
    &unknown_cov_type::RULE,
    &use_lsdv::RULE,
    &weights_column_name::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[(
    "linearmodels/deprecated-in-linearmodels",
    FixSafety::Unsafe,
    "`lsmr_options` -> `absorb_options` + `method=\"lsmr\"` changes `method=\"auto\"` solver selection and stays unconditionally unsafe; removing unused `from linearmodels.__future__ import ordering` requires linearmodels >= 5.0 and stays unsafe until a floor is declared.",
)];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    deprecated_in_linearmodels::check_stmt(checker, stmt);
    removed_in_linearmodels::check_stmt(checker, stmt);
}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    time_before_entity_index::check(checker, call);
    let Some(callee) = callee(checker, call) else {
        return;
    };
    kernel_default_bandwidth::check(checker, call, callee);
    weights_column_name::check(checker, call, callee);
    match callee {
        Callee::Function(name) => {
            absorb_not_categorical::check(checker, call, name);
            first_difference_constant::check_exog(checker, call, name);
            invalid_compare_precision::check(checker, call, name);
            iv_arguments_swapped::check(checker, call, name);
            iv_missing_arguments::check(checker, call, name);
            iv_without_exog::check(checker, call, name);
            manual_two_stage::check(checker, call, name);
            panel_ols_without_effects::check(checker, call, name);
            too_many_effects::check(checker, call, name);
        }
        Callee::Builder {
            class,
            method: "from_formula",
        } => {
            effects_keyword_with_formula::check(checker, call, class);
            effects_outside_panel_ols::check(checker, call, class);
            first_difference_constant::check_formula(checker, call, class);
            formula_power_term::check(checker, call);
            formula_without_constant::check(checker, call, class);
            panel_ols_without_effects::check_formula(checker, call, class);
            too_many_effects::check_formula(checker, call, class);
        }
        Callee::Builder { .. } => {}
        Callee::Fit(model) => {
            clustered_without_clusters::check(checker, call, model);
            cov_option_without_cov_type::check(checker, call, model);
            deprecated_in_linearmodels::check_fit(checker, call, model);
            panel_default_covariance::check(checker, call, model);
            unknown_cov_type::check(checker, call, model);
            use_lsdv::check(checker, call, model);
        }
    }
}

#[inline]
pub fn check_attribute<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
    deprecated_in_linearmodels::check_attribute(checker, attr);
    removed_in_linearmodels::check_attribute(checker, attr);
    statsmodels_result_name::check(checker, attr);
}

/// The panel models that default to the unadjusted covariance and can cluster by entity or time.
const PANEL_MODELS: &[&str] = &[
    "PanelOLS",
    "PooledOLS",
    "RandomEffects",
    "FirstDifferenceOLS",
];

/// Every model of `linearmodels`.
const ALL_MODELS: &[&str] = &[
    "PanelOLS",
    "PooledOLS",
    "RandomEffects",
    "BetweenOLS",
    "FirstDifferenceOLS",
    "FamaMacBeth",
    "OLS",
    "IV2SLS",
    "IVLIML",
    "IVGMM",
    "IVGMMCUE",
    "IVJIVE",
    "AbsorbingLS",
    "SUR",
    "IV3SLS",
    "IVSystemGMM",
    "TradedFactorModel",
    "LinearFactorModel",
    "LinearFactorModelGMM",
];

/// The asset pricing models.
const FACTOR_MODELS: &[&str] = &[
    "TradedFactorModel",
    "LinearFactorModel",
    "LinearFactorModelGMM",
];

/// The models that take `dependent`, `exog`, `endog` and `instruments`, in that order.
const INSTRUMENT_MODELS: &[&str] = &["IV2SLS", "IVGMM", "IVGMMCUE", "IVJIVE", "IVLIML"];

/// What a call calls, where `linearmodels` is involved.
#[derive(Clone, Copy)]
pub enum Callee<'a> {
    /// A class or function of `linearmodels`, such as `PanelOLS(...)` or `compare(...)`.
    Function(&'a str),
    /// A class method that builds a model, such as `PanelOLS.from_formula(...)`.
    Builder { class: &'a str, method: &'a str },
    /// `<model>.fit(...)` on an object of any type.
    Fit(&'a Expr),
}

pub(crate) fn callee<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> Option<Callee<'a>> {
    if checker.resolves_unambiguously_to_module(&call.func, "linearmodels") {
        let qualified_name = checker.semantic().resolve_qualified_name(&call.func)?;
        return match qualified_name.segments() {
            [
                "linearmodels",
                ..,
                class,
                method @ ("from_formula" | "multivariate_ls" | "multivariate_iv"),
            ] => Some(Callee::Builder { class, method }),
            ["linearmodels", .., name] => Some(Callee::Function(name)),
            _ => None,
        };
    }
    match call.func.as_ref() {
        Expr::Attribute(func) if func.attr.as_str() == "fit" => Some(Callee::Fit(&func.value)),
        _ => None,
    }
}

/// Returns `true` if `expr` builds a model of one of `classes`, or is a variable that is only
/// assigned such models.
pub(crate) fn is_model<'a>(checker: &Checker<'a>, expr: &'a Expr, classes: &[&str]) -> bool {
    let is_built = |value: &'a Expr| {
        matches!(value, Expr::Call(call)
        if matches!(
            callee(checker, call),
            Some(Callee::Function(class) | Callee::Builder { class, .. })
                if classes.contains(&class)
        ))
    };
    is_built(expr) || checker.all_assignments_match(expr, is_built)
}

/// Returns `true` if `expr` is `<model>.fit(...)` for a model of one of `classes`, or is a variable
/// that is only assigned such results.
pub(crate) fn is_result<'a>(checker: &Checker<'a>, expr: &'a Expr, classes: &[&str]) -> bool {
    let is_fit = |value: &'a Expr| {
        matches!(value, Expr::Call(call)
            if matches!(callee(checker, call), Some(Callee::Fit(model))
                if is_model(checker, model, classes)))
    };
    is_fit(expr) || checker.all_assignments_match(expr, is_fit)
}

/// Returns `true` if a call unpacks `*args` or `**kwargs`, which can hold any argument.
pub(crate) fn has_unpacking(arguments: &Arguments) -> bool {
    has_keyword_unpacking(arguments) || arguments.args.iter().any(Expr::is_starred_expr)
}

/// Returns `true` where the code expects an error: in a `with` block that asserts one, in a `try`
/// that catches one, and behind a check for an attribute or a version.
pub(crate) fn expected_to_raise(checker: &Checker<'_>) -> bool {
    let is_probe = |expr: &Expr| {
        last_identifier(expr)
            .is_some_and(|name| matches!(name, "hasattr" | "getattr" | "__version__"))
    };
    arch::expected_to_raise(checker)
        || checker
            .semantic()
            .current_statements()
            .any(|stmt| match stmt {
                Stmt::Try(try_stmt) => !try_stmt.handlers.is_empty(),
                Stmt::If(if_stmt) => any_over_expr(&if_stmt.test, is_probe),
                _ => false,
            })
        || checker
            .semantic()
            .current_expressions()
            .any(|expr| expr.is_if_expr() && any_over_expr(expr, is_probe))
}

/// The name of the first keyword of a call that is one of `names`.
pub(crate) fn first_keyword<'a>(call: &'a ExprCall, names: &[&str]) -> Option<&'a str> {
    call.arguments
        .keywords
        .iter()
        .filter_map(|keyword| keyword.arg.as_deref())
        .find(|name| names.contains(name))
}

/// A formula that is written as one string literal without interpolation.
#[derive(Clone, Copy)]
pub struct Formula<'a> {
    /// The source text between the quotes.
    pub text: &'a str,
    pub text_range: TextRange,
    range: TextRange,
}

impl Formula<'_> {
    /// Replace the text between the quotes.
    pub(crate) fn rewrite(self, text: String) -> Edit {
        Edit::range_replacement(text, self.text_range)
    }
}

impl Ranged for Formula<'_> {
    fn range(&self) -> TextRange {
        self.range
    }
}

pub(crate) fn formula_literal<'a>(checker: &Checker<'a>, expr: &Expr) -> Option<Formula<'a>> {
    let text_range = match expr {
        Expr::StringLiteral(string) => string.as_single_part_string()?.content_range(),
        Expr::FString(string) => {
            let part = string.as_single_part_fstring()?;
            if part.elements.interpolations().next().is_some() {
                return None;
            }
            TextRange::new(
                part.start() + part.flags.opener_len(),
                part.end() - part.flags.closer_len(),
            )
        }
        _ => return None,
    };
    Some(Formula {
        text: checker.slice(text_range),
        text_range,
        range: expr.range(),
    })
}

/// The words of a formula, such as the names of columns, functions and effects.
pub(crate) fn formula_words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !is_word_char(c))
}

/// Returns `true` for a formula with a term such as `C(occupation)`.
pub(crate) fn has_categorical_term(formula: &str) -> bool {
    formula
        .match_indices("C(")
        .any(|(start, _)| !formula[..start].ends_with(is_word_char))
}

pub(crate) fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The literal formulas of a `from_formula` call, which takes one or a dictionary of them.
pub(crate) fn formulas<'a>(checker: &Checker<'a>, call: &ExprCall) -> Vec<Formula<'a>> {
    match call.arguments.args.first() {
        Some(Expr::Dict(equations)) => equations
            .iter_values()
            .filter_map(|equation| formula_literal(checker, equation))
            .collect(),
        Some(formula) => formula_literal(checker, formula).into_iter().collect(),
        None => keyword_value(call, "formula")
            .and_then(|formula| formula_literal(checker, formula))
            .into_iter()
            .collect(),
    }
}

/// A term of a formula, as byte offsets into its text.
pub struct Term {
    /// The `~` or `+` before the term.
    pub operator: usize,
    pub start: usize,
    pub end: usize,
    /// The start of what follows the term.
    pub next: usize,
}

/// The terms after `~` or `+` that consist only of what `term_len` measures at their start.
pub(crate) fn formula_terms(
    text: &str,
    term_len: fn(&str) -> Option<usize>,
) -> impl Iterator<Item = Term> {
    text.match_indices(['~', '+'])
        .filter_map(move |(operator, _)| {
            let start = skip_whitespace(text, operator + 1);
            let end = start + term_len(&text[start..])?;
            let next = skip_whitespace(text, end);
            let is_whole = text[next..]
                .chars()
                .next()
                .is_none_or(|c| matches!(c, '+' | '[' | ']' | '}' | '"' | '\''));
            is_whole.then_some(Term {
                operator,
                start,
                end,
                next,
            })
        })
}

/// The offset of the first character at or after `offset` that is not whitespace.
pub(crate) fn skip_whitespace(text: &str, offset: usize) -> usize {
    text.len() - text[offset..].trim_start().len()
}
