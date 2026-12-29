use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "statsmodels/compare-f-test-robust-covariance",
    name: "compare-f-test-robust-covariance",
    pack: Pack::Statsmodels,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Use a Wald test rather than a classical F-test with robust OLS covariance.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::super::{StatsmodelsCallee, statsmodels_callee};
    use super::RULE;
    use crate::checker::Checker;
    use crate::diagnostic::Evidence;
    use crate::types::unique_reaching_call;
    use ruff_python_ast::{Expr, ExprCall};
    use ruff_text_size::Ranged;

    pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, full: &'a Expr) {
        let Some(restricted) = call.arguments.find_argument_value("restricted", 0) else {
            return;
        };
        let Some((full, robust_full)) = ols_result(checker, full) else {
            return;
        };
        let Some((restricted, robust_restricted)) = ols_result(checker, restricted) else {
            return;
        };
        if robust_full || robust_restricted {
            let mut diagnostic = checker.diagnostic(&RULE, call.range(), "Statsmodels compare_f_test uses residual sums of squares and still returns a classical p-value with robust covariance. Use a Wald test on the full model for the intended restrictions.");
            diagnostic.evidence.extend([full, restricted]);
            checker.emit(diagnostic);
        }
    }

    fn ols_result<'a>(checker: &Checker<'a>, result: &'a Expr) -> Option<(Evidence, bool)> {
        let facts = checker.facts()?;
        let origin = unique_reaching_call(facts, result)?;
        let method = origin.func.as_attribute_expr()?;
        let converted = method.attr.as_str() == "get_robustcov_results";
        let fit = if converted {
            if !origin.arguments.is_empty() && !robust_covariance(origin, 0) {
                return None;
            }
            method.value.as_call_expr()?
        } else {
            origin
        };
        let method = fit.func.as_attribute_expr()?;
        if method.attr.as_str() != "fit"
            || !matches!(
                statsmodels_callee(checker, &method.value.as_call_expr()?.func),
                Some(
                    StatsmodelsCallee::Function("OLS" | "ols")
                        | StatsmodelsCallee::FromFormula("OLS")
                )
            )
        {
            return None;
        }
        let evidence = facts.instance_evidence(result, "statsmodels", |module, name| {
            module == "statsmodels.regression.linear_model"
                && matches!(
                    name,
                    "RegressionResultsWrapper" | "OLSResults" | "RegressionResults"
                )
        })?;
        Some((evidence, converted || robust_covariance(fit, 1)))
    }

    fn robust_covariance(call: &ExprCall, index: usize) -> bool {
        let args = &call.arguments;
        let cov_type = args
            .find_keyword("cov_type")
            .map(|kw| &kw.value)
            .or_else(|| {
                if args.args.iter().any(Expr::is_starred_expr) {
                    return None;
                }
                args.find_positional(index)
            });
        let Some(Expr::StringLiteral(s)) = cov_type else {
            return false;
        };
        matches!(
            s.value.to_str().to_ascii_lowercase().as_str(),
            "hc0"
                | "hc1"
                | "hc2"
                | "hc3"
                | "hac"
                | "cluster"
                | "cluster-jk"
                | "cluster-crv3"
                | "hac-panel"
                | "hac-groupsum"
        )
    }
}
