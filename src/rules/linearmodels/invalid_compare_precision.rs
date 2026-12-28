use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::keyword_value;
use crate::rules::linearmodels::expected_to_raise;

pub static RULE: RuleMeta = RuleMeta {
    id: "linearmodels/invalid-compare-precision",
    name: "invalid-compare-precision",
    pack: Pack::Linearmodels,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use a precision that compare takes.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    if name != "compare" || !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(Expr::StringLiteral(precision)) = keyword_value(call, "precision") else {
        return;
    };
    let Some(literal) = precision.as_single_part_string() else {
        return;
    };
    let value = literal.value.to_ascii_lowercase();
    let replacement = match value.as_str() {
        "tstats" | "std_errors" | "std-errors" | "pvalues" => return,
        "se" | "stderr" | "std_err" | "bse" => Some("std_errors"),
        "t" | "tstat" | "t-stats" => Some("tstats"),
        "p" | "pvalue" => Some("pvalues"),
        _ => None,
    };
    if expected_to_raise(checker) {
        return;
    }
    let source = checker.slice(precision);
    let message = if replacement.is_some() {
        format!(
            "In linearmodels, compare takes \"tstats\", \"std_errors\" or \"pvalues\" for precision, and {source} raises ValueError with \"Unknown precision value.\" Write the name that compare takes for the same number, such as precision=\"std_errors\" for \"se\"."
        )
    } else {
        format!(
            "In linearmodels, compare takes \"tstats\", \"std_errors\" or \"pvalues\" for precision, and {source} raises ValueError with \"Unknown precision value.\" Write precision=\"std_errors\" for standard errors under the coefficients."
        )
    };
    let fix = replacement.map(|name| {
        Fix::unsafe_edit(Edit::range_replacement(
            name.to_string(),
            literal.content_range(),
        ))
    });
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}
