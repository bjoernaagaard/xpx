pub mod arch;
pub mod category_encoders;
pub mod coreforecast;
pub mod cvxpy;
pub mod dspy;
pub mod effector;
pub mod feature_engine;
pub mod feature_engineering;
pub mod fippy;
pub mod glum;
pub mod hamilton;
pub mod hierarchicalforecast;
pub mod interpret;
pub mod lightgbm;
pub mod linearmodels;
pub mod mapie;
pub mod mlforecast;
pub mod model_diagnostics;
pub mod numpy;
pub mod optbinning;
pub mod optimize;
pub mod optuna;
pub mod optuna_integration;
pub mod pandas;
pub mod plotly;
pub mod polars;
pub mod pymc;
pub mod pymoo;
pub mod python;
pub mod quantile_forest;
pub mod scipy;
pub mod shap;
pub mod skfolio;
pub mod sklearn;
pub mod sklego;
pub mod skore;
pub mod skrub;
pub mod statsforecast;
pub mod statsmodels;
pub mod time_series;
pub mod tslearn;
pub mod untangle;
pub mod utilsforecast;
pub mod venn_abers;
pub mod xgboost;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::Pack;

/// `LightGBM` and `XGBoost` use different names for the same validation options.
#[cfg(feature = "typed")]
fn unweighted_validation(
    args: &ruff_python_ast::Arguments,
    validation: &[&str],
    eval_weight: &str,
) -> bool {
    let supplied = |key| {
        args.find_keyword(key)
            .is_some_and(|kw| !kw.value.is_none_literal_expr())
    };
    supplied("sample_weight")
        && validation.iter().copied().any(supplied)
        && !supplied(eval_weight)
        && args.keywords.iter().all(|kw| kw.arg.is_some())
}

// Typed rules join the normal AST walk. Only dispatch into a typed pack when
// both its import gate and the effective per-file selectors allow it.
#[cfg(feature = "typed")]
fn check_typed_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if checker.facts().is_none() {
        return;
    }
    if checker.is_typed_pack_active(Pack::Lightgbm) {
        lightgbm::check_typed_call(checker, call);
    }
    if checker.is_typed_pack_active(Pack::Xgboost) {
        xgboost::check_typed_call(checker, call);
    }
    if checker.is_typed_pack_active(Pack::Sklearn) {
        sklearn::check_typed_call(checker, call);
    }
    if checker.is_typed_pack_active(Pack::Statsmodels) {
        statsmodels::check_typed_call(checker, call);
    }
    if checker.is_typed_pack_active(Pack::Polars) {
        polars::check_typed_call(checker, call);
        #[cfg(test)]
        crate::types::engine::tests::check_probe(checker, call);
    }
    if checker.is_typed_pack_active(Pack::Numpy) {
        numpy::check_typed_call(checker, call);
    }
    if checker.is_typed_pack_active(Pack::Pandas) {
        pandas::check_typed_call(checker, call);
    }
    if checker.is_typed_pack_active(Pack::Skfolio) {
        skfolio::typed::check_typed_call(checker, call);
    }
    if checker.is_typed_pack_active(Pack::Plotly) {
        plotly::check_typed_call(checker, call);
    }
}

#[cfg(feature = "typed")]
fn check_typed_expr<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    if checker.is_typed_pack_active(Pack::Polars) && checker.facts().is_some() {
        polars::check_typed_expr(checker, expr);
    }
    if checker.is_typed_pack_active(Pack::Pandas) && checker.facts().is_some() {
        pandas::check_typed_expr(checker, expr);
    }
}

#[cfg(feature = "typed")]
fn check_typed_attribute<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
    if checker.is_typed_pack_active(Pack::Skfolio) && checker.facts().is_some() {
        skfolio::typed::check_typed_attribute(checker, attr);
    }
    if checker.is_typed_pack_active(Pack::Plotly) && checker.facts().is_some() {
        plotly::check_typed_attribute(checker, attr);
    }
}

#[cfg(feature = "typed")]
fn check_typed_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if checker.is_typed_pack_active(Pack::Skfolio) && checker.facts().is_some() {
        skfolio::typed::check_typed_stmt(checker, stmt);
    }
    if checker.is_typed_pack_active(Pack::Pandas) && checker.facts().is_some() {
        pandas::check_typed_stmt(checker, stmt);
    }
    if checker.is_typed_pack_active(Pack::Plotly) && checker.facts().is_some() {
        plotly::check_typed_stmt(checker, stmt);
    }
    if let Stmt::Assign(assign) = stmt
        && checker.is_typed_pack_active(Pack::Untangle)
        && checker.is_rule_enabled(&untangle::dotted_symbol_alias::RULE)
    {
        untangle::dotted_symbol_alias::check(checker, assign);
    }
}

#[cfg(feature = "typed")]
pub(crate) fn finish_typed_module(checker: &mut Checker<'_>) {
    if checker.is_typed_pack_active(Pack::Pandas) {
        pandas::finish_typed_module(checker);
    }
    if checker.is_typed_pack_active(Pack::Plotly) && checker.facts().is_some() {
        plotly::finish(checker);
    }
}

macro_rules! define_hook_dispatch {
    ($hook:ident, $node_ty:ty, $g1:ident, $g2:ident, $g3:ident, $g4:ident, $g5:ident $(, $typed:ident)?) => {
        pub fn $hook<'a>(checker: &mut Checker<'a>, node: &'a $node_ty) {
            $g1(checker, node);
            $g2(checker, node);
            $g3(checker, node);
            $g4(checker, node);
            $g5(checker, node);
            $(
                #[cfg(feature = "typed")]
                $typed(checker, node);
            )?
        }

        fn $g1<'a>(checker: &mut Checker<'a>, node: &'a $node_ty) {
            if checker.is_pack_active(Pack::Arch) {
                arch::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::CategoryEncoders) {
                category_encoders::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Cvxpy) {
                cvxpy::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Dspy) {
                dspy::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Effector) {
                effector::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::FeatureEngineering) {
                feature_engineering::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::FeatureEngine) {
                feature_engine::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Fippy) {
                fippy::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Glum) {
                glum::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Hamilton) {
                hamilton::$hook(checker, node);
            }
        }

        fn $g2<'a>(checker: &mut Checker<'a>, node: &'a $node_ty) {
            if checker.is_pack_active(Pack::Interpret) {
                interpret::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Lightgbm) {
                lightgbm::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Linearmodels) {
                linearmodels::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Mapie) {
                mapie::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::ModelDiagnostics) {
                model_diagnostics::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Numpy) {
                numpy::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Optbinning) {
                optbinning::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Optuna) {
                optuna::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::OptunaIntegration) {
                optuna_integration::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Pandas) {
                pandas::$hook(checker, node);
            }
        }

        fn $g3<'a>(checker: &mut Checker<'a>, node: &'a $node_ty) {
            if checker.is_pack_active(Pack::Plotly) {
                plotly::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Polars) {
                polars::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Pymc) {
                pymc::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Pymoo) {
                pymoo::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Python) {
                python::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::QuantileForest) {
                quantile_forest::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Scipy) {
                scipy::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Shap) {
                shap::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Skfolio) {
                skfolio::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Sklearn) {
                sklearn::$hook(checker, node);
            }
        }

        fn $g4<'a>(checker: &mut Checker<'a>, node: &'a $node_ty) {
            if checker.is_pack_active(Pack::Sklego) {
                sklego::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Skore) {
                skore::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Skrub) {
                skrub::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::TimeSeries) {
                time_series::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Tslearn) {
                tslearn::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::VennAbers) {
                venn_abers::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Xgboost) {
                xgboost::$hook(checker, node);
            }
        }

        fn $g5<'a>(checker: &mut Checker<'a>, node: &'a $node_ty) {
            if checker.is_pack_active(Pack::Coreforecast) {
                coreforecast::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Hierarchicalforecast) {
                hierarchicalforecast::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Mlforecast) {
                mlforecast::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Statsforecast) {
                statsforecast::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Statsmodels) {
                statsmodels::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Utilsforecast) {
                utilsforecast::$hook(checker, node);
            }
            if checker.is_pack_active(Pack::Optimize) {
                optimize::$hook(checker, node);
            }
        }
    };
}

define_hook_dispatch!(
    check_module,
    ModModule,
    check_module_g1,
    check_module_g2,
    check_module_g3,
    check_module_g4,
    check_module_g5
);
define_hook_dispatch!(
    check_stmt,
    Stmt,
    check_stmt_g1,
    check_stmt_g2,
    check_stmt_g3,
    check_stmt_g4,
    check_stmt_g5,
    check_typed_stmt
);
define_hook_dispatch!(
    check_expr,
    Expr,
    check_expr_g1,
    check_expr_g2,
    check_expr_g3,
    check_expr_g4,
    check_expr_g5,
    check_typed_expr
);
define_hook_dispatch!(
    check_call,
    ExprCall,
    check_call_g1,
    check_call_g2,
    check_call_g3,
    check_call_g4,
    check_call_g5,
    check_typed_call
);
define_hook_dispatch!(
    check_attribute,
    ExprAttribute,
    check_attribute_g1,
    check_attribute_g2,
    check_attribute_g3,
    check_attribute_g4,
    check_attribute_g5,
    check_typed_attribute
);
