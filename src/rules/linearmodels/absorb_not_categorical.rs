use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::keyword_value;

pub static RULE: RuleMeta = RuleMeta {
    id: "linearmodels/absorb-not-categorical",
    name: "absorb-not-categorical",
    pack: Pack::Linearmodels,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Cast the columns that AbsorbingLS absorbs to the category dtype.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    if name != "AbsorbingLS" || !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(absorb) = keyword_value(call, "absorb") else {
        return;
    };
    if absorb.is_none_literal_expr() || mentions_categorical(checker.source()) {
        return;
    }
    let message = format!(
        "In linearmodels, AbsorbingLS absorbs a column as fixed effects only when its dtype is categorical. A numeric column is absorbed as one continuous regressor. With an integer firm id the coefficient was 3.397, the same as with no absorb, against 1.022 with the id as a category, where the true value is 1.0. This file never makes a categorical, so check the dtypes, or pass {}.astype(\"category\").",
        checker.slice(absorb)
    );
    let fix = matches!(
        absorb,
        Expr::Name(_) | Expr::Subscript(_) | Expr::Attribute(_) | Expr::Call(_)
    )
    .then(|| {
        Fix::unsafe_edit(Edit::insertion(
            ".astype(\"category\")".to_string(),
            absorb.end(),
        ))
    });
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

/// Returns `true` if the file makes a categorical anywhere, which can be the absorbed column.
fn mentions_categorical(source: &str) -> bool {
    source.contains("category")
        || source.contains("Categorical")
        || source
            .match_indices("cut(")
            .any(|(start, _)| !source[..start].ends_with(|c: char| c.is_alphanumeric() || c == '_'))
}
