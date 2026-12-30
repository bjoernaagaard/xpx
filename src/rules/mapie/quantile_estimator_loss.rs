use crate::checker::Checker;
use crate::edits::set_keyword;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{has_keyword_unpacking, keyword_value};

use super::expected_to_raise;
use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "mapie/quantile-estimator-loss",
    name: "quantile-estimator-loss",
    pack: Pack::Mapie,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use a quantile loss for conformalized quantile regression.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(Expr::Call(base)) = call.arguments.find_argument_value("estimator", 0) else {
        return;
    };
    let Some(path) = checker.semantic().resolve_qualified_name(&base.func) else {
        return;
    };
    let [root @ ("sklearn" | "lightgbm"), .., name] = path.segments() else {
        return;
    };
    if !checker.resolves_unambiguously_to_module(&base.func, root) || expected_to_raise(checker) {
        return;
    }
    let (message, fix) = match *name {
        "GradientBoostingRegressor" | "HistGradientBoostingRegressor" | "LGBMRegressor" => {
            if has_keyword_unpacking(&base.arguments)
                || ["loss", "objective"]
                    .iter()
                    .filter_map(|k| keyword_value(base, k))
                    .any(|v| {
                        v.as_string_literal_expr()
                            .is_none_or(|s| s.value.to_str() == "quantile")
                    })
            {
                return;
            }
            if *name == "LGBMRegressor" {
                (
                    "Set objective='quantile' with an alpha on LGBMRegressor.",
                    None,
                )
            } else {
                let fix = if base.arguments.args.is_empty() {
                    set_keyword(checker, &base.arguments, "loss", r#""quantile""#)
                        .map(Fix::unsafe_edit)
                } else {
                    None
                };
                (
                    "Set loss='quantile' on the base estimator. MAPIE sets the quantile level.",
                    fix,
                )
            }
        }
        "LinearRegression"
        | "Ridge"
        | "RidgeCV"
        | "Lasso"
        | "LassoCV"
        | "ElasticNet"
        | "ElasticNetCV"
        | "SGDRegressor"
        | "HuberRegressor"
        | "RandomForestRegressor"
        | "ExtraTreesRegressor"
        | "DecisionTreeRegressor"
        | "AdaBoostRegressor"
        | "BaggingRegressor"
        | "KNeighborsRegressor"
        | "SVR"
        | "MLPRegressor"
        | "GaussianProcessRegressor" => (
            "MAPIE cannot use this estimator for quantile loss. Use QuantileRegressor or a supported boosting model with quantile loss.",
            None,
        ),
        _ => return,
    };
    checker.report_full(&RULE, RULE.severity, base.range(), message, fix);
}
