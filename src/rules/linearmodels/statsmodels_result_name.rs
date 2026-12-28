use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprAttribute, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::linearmodels::{ALL_MODELS, expected_to_raise, is_result};
use crate::rules::pandas::deletion;

pub static RULE: RuleMeta = RuleMeta {
    id: "linearmodels/statsmodels-result-name",
    name: "statsmodels-result-name",
    pack: Pack::Linearmodels,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Read a linearmodels result by the names that linearmodels gives it.",
};

/// The models whose results have `s2`, `resid_ss` and `f_statistic`.
const SINGLE_EQUATION_MODELS: &[&str] = &[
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
];

/// The models whose results have residuals, which is all but the factor models.
const MODELS_WITH_RESIDUALS: &[&str] = &[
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
];

/// The names of a statsmodels result that a linearmodels result has under no other name, or not on
/// every model.
const NAMES_WITHOUT_EQUIVALENT: &[&str] = &[
    "HC0_se",
    "HC1_se",
    "HC2_se",
    "HC3_se",
    "aic",
    "bic",
    "centered_tss",
    "compare_f_test",
    "compare_lm_test",
    "compare_lr_test",
    "condition_number",
    "conf_int_el",
    "cov_HC0",
    "cov_HC1",
    "cov_HC2",
    "cov_HC3",
    "cov_kwds",
    "cov_params",
    "eigenvals",
    "el_test",
    "ess",
    "f_test",
    "get_influence",
    "get_prediction",
    "get_robustcov_results",
    "info_criteria",
    "initialize",
    "k_constant",
    "llf",
    "load",
    "mse_model",
    "mse_total",
    "normalized_cov_params",
    "outlier_test",
    "remove_data",
    "resid_pearson",
    "save",
    "scale",
    "summary2",
    "t_test",
    "t_test_pairwise",
    "uncentered_tss",
    "use_t",
    "wald_test_terms",
    "wresid",
];

pub fn check<'a>(checker: &mut Checker<'a>, attribute: &'a ExprAttribute) {
    let name = attribute.attr.as_str();
    let (models, replacement) = match name {
        "summary" => (ALL_MODELS, None),
        "bse" => (ALL_MODELS, Some("std_errors")),
        "tvalues" => (ALL_MODELS, Some("tstats")),
        "resid" => (MODELS_WITH_RESIDUALS, Some("resids")),
        "fittedvalues" => (MODELS_WITH_RESIDUALS, Some("fitted_values")),
        "ssr" => (SINGLE_EQUATION_MODELS, Some("resid_ss")),
        "mse_resid" => (SINGLE_EQUATION_MODELS, Some("s2")),
        "fvalue" => (SINGLE_EQUATION_MODELS, Some("f_statistic.stat")),
        "f_pvalue" => (SINGLE_EQUATION_MODELS, Some("f_statistic.pval")),
        _ if NAMES_WITHOUT_EQUIVALENT.contains(&name) => (ALL_MODELS, None),
        _ => return,
    };
    if !attribute.ctx.is_load() || !checker.is_rule_enabled(&RULE) || expected_to_raise(checker) {
        return;
    }
    let result = attribute.value.as_ref();
    if name == "summary" {
        if let Some(call) = call_without_arguments(checker, attribute)
            && is_result(checker, result, models)
        {
            report_summary_call(checker, call, result);
        }
    } else if is_result(checker, result, models) {
        let message = message(name, checker.slice(result), replacement);
        let fix = replacement.map(|new| {
            Fix::unsafe_edit(Edit::range_replacement(
                new.to_string(),
                attribute.attr.range(),
            ))
        });
        checker.report_full(&RULE, RULE.severity, attribute.range(), message, fix);
    } else if matches!(name, "ssr" | "mse_resid" | "fvalue" | "f_pvalue")
        && is_result(checker, result, ALL_MODELS)
    {
        let message = format!(
            "This linearmodels result raises AttributeError for {name}, a statsmodels result name. System and factor results expose neither s2 nor f_statistic. For ssr on a system result, read resid_ss. Factor results have no resid_ss."
        );
        checker.report(&RULE, attribute.range(), message);
    }
}

/// The call `<attribute>()` around the current expression.
fn call_without_arguments<'a>(
    checker: &Checker<'a>,
    attribute: &ExprAttribute,
) -> Option<&'a ExprCall> {
    let call = checker
        .semantic()
        .current_expression_parent()?
        .as_call_expr()?;
    (call.arguments.is_empty() && call.func.range() == attribute.range()).then_some(call)
}

fn report_summary_call(checker: &mut Checker<'_>, call: &ExprCall, result: &Expr) {
    let result = checker.slice(result);
    let message = format!(
        "summary is a property on a linearmodels result, so {result}.summary() calls the table it returns and raises TypeError, 'Summary' object is not callable. Write {result}.summary, as in print({result}.summary)."
    );
    let fix = deletion(checker, call.arguments.range());
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

fn message(name: &str, result: &str, replacement: Option<&str>) -> String {
    let what = match name {
        "bse" => "standard errors",
        "tvalues" => "t statistics",
        "resid" => "residuals",
        "fittedvalues" => "fitted values",
        _ if replacement.is_some() => {
            return format!(
                "This linearmodels result raises AttributeError for {name}, a statsmodels result name. Write the linearmodels name, which is resid_ss for ssr, s2 for mse_resid, f_statistic.stat for fvalue and f_statistic.pval for f_pvalue."
            );
        }
        _ => {
            return format!(
                "This linearmodels result raises AttributeError for {name}, a statsmodels result name. Read cov for the covariance matrix. For llf, panel results provide loglik. For t_test or f_test, panel and instrument results provide wald_test. To change the covariance estimator, fit the model again with cov_type. There is no aic or bic."
            );
        }
    };
    let new = replacement.unwrap_or(name);
    format!(
        "A linearmodels result has no {name} and raises AttributeError. The {what} are {result}.{new}."
    )
}
