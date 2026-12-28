use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{ArgOrKeyword, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::has_valid_import_binding;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/skfolio-estimator-on-optimizer",
    name: "skfolio-estimator-on-optimizer",
    pack: Pack::Skfolio,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Place moment estimators in an EmpiricalPrior instead of directly on the optimizer.",
};

const MESSAGE: &str = "MeanRisk and RiskBudgeting raise TypeError for direct mu_estimator or covariance_estimator keywords. Configure these estimators in a skfolio EmpiricalPrior.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    let mu = args.find_keyword("mu_estimator");
    let cov = args.find_keyword("covariance_estimator");
    let Some(kw) = mu.or(cov) else {
        return;
    };
    if (mu.is_some() && cov.is_some()) || args.find_keyword("prior_estimator").is_some() {
        checker.report(&RULE, call.range(), MESSAGE);
        return;
    }
    let fix = (!args.iter_source_order().any(ArgOrKeyword::is_variadic)
        && has_valid_import_binding(
            checker,
            "EmpiricalPrior",
            &["skfolio", "prior", "EmpiricalPrior"],
            call.start(),
        ))
    .then(|| {
        Fix::unsafe_edit(Edit::range_replacement(
            format!("prior_estimator=EmpiricalPrior({})", checker.slice(kw)),
            kw.range(),
        ))
    });
    checker.report_full(&RULE, RULE.severity, kw.range(), MESSAGE, fix);
}
