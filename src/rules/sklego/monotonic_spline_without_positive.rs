use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_python_ast::helpers::is_const_true;
use ruff_text_size::Ranged;

use super::pipeline_contains;
use crate::checker::Checker;
use crate::edits::append_keyword;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/monotonic-spline-without-positive",
    name: "monotonic-spline-without-positive",
    pack: Pack::Sklego,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Constrain the linear model after `MonotonicSplineTransformer` with `positive=True`.",
};

const MESSAGE: &str = "MonotonicSplineTransformer produces monotone I-spline bases whose prediction monotonicity holds only when the linear model constrains coefficients with positive=True. Pass positive=True on the linear regressor or document why unconstrained signs are intended.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let mut edit = None;
    let found = pipeline_contains(checker, |model, name| {
        if !matches!(
            name,
            "LinearRegression"
                | "Ridge"
                | "Lasso"
                | "LassoCV"
                | "ElasticNet"
                | "ElasticNetCV"
                | "LADRegression"
                | "QuantileRegression"
                | "ImbalancedLinearRegression"
        ) {
            return false;
        }
        let args = &model.arguments;
        if has_keyword_unpacking(args) {
            return false;
        }
        edit = if let Some(kw) = args.find_keyword("positive") {
            if is_const_true(&kw.value) {
                return false;
            }
            (!checker
                .indexer()
                .comment_ranges()
                .intersects(kw.value.range()))
            .then(|| Edit::range_replacement("True".into(), kw.value.range()))
        } else {
            append_keyword(checker, args, "positive=True")
        };
        true
    });
    if found {
        checker.report_full(
            &RULE,
            RULE.severity,
            call.range(),
            MESSAGE,
            edit.map(Fix::unsafe_edit),
        );
    }
}
