use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/log-of-dist-method",
    name: "log-of-dist-method",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use distribution log methods to avoid tail underflow.",
};

pub fn check(checker: &mut Checker<'_>, log: &ExprCall, inner: &ExprCall) {
    let Expr::Attribute(attr) = &*inner.func else {
        return;
    };
    let method = attr.attr.as_str();
    if super::has_comment(checker, log)
        || !super::distribution_matches(checker, &attr.value, |dist| measured(method, dist))
    {
        return;
    }
    let mut replacement = checker.slice(inner).to_owned();
    replacement.insert_str((attr.attr.start() - inner.start()).to_usize(), "log");
    checker.report_with_fix(
        &RULE,
        log.range(),
        format!(
            "Taking the log of {method} can lose precision in the tails. Use log{method} directly."
        ),
        Fix::unsafe_edit(Edit::range_replacement(replacement, log.range())),
    );
}

fn measured(method: &str, dist: &str) -> bool {
    match method {
        "pdf" | "pmf" => matches!(
            dist,
            "norm"
                | "chi2"
                | "gamma"
                | "expon"
                | "logistic"
                | "beta"
                | "lognorm"
                | "cauchy"
                | "poisson"
                | "geom"
        ),
        "cdf" => matches!(
            dist,
            "norm"
                | "t"
                | "chi2"
                | "gamma"
                | "expon"
                | "logistic"
                | "beta"
                | "lognorm"
                | "cauchy"
                | "pareto"
                | "laplace"
        ),
        "sf" => matches!(
            dist,
            "norm"
                | "t"
                | "chi2"
                | "gamma"
                | "expon"
                | "logistic"
                | "lognorm"
                | "f"
                | "cauchy"
                | "geom"
                | "laplace"
        ),
        _ => false,
    }
}
