use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{expected_to_raise, has_unpacking, instance, keyword, leaf, member, time_series};
use crate::edits::remove_keyword_argument;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    AnyNodeRef, Expr, ExprCall, Keyword, Stmt, StmtImportFrom, helpers::any_over_expr,
};
use ruff_python_semantic::Imported;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "mapie/removed-in-mapie",
    name: "removed-in-mapie",
    pack: Pack::Mapie,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Migrate removed MAPIE imports, arguments and methods.",
};

pub fn check<'a>(checker: &mut Checker<'a>, node: AnyNodeRef<'a>) {
    match node {
        AnyNodeRef::StmtImportFrom(import) if import.level == 0 => imports(checker, import),
        AnyNodeRef::StmtImport(import) if !compatibility(checker) => {
            for alias in &import.names {
                let module = alias.name.as_str();
                if removed_module(module) || module == "mapie.mondrian" {
                    checker.report(&RULE,alias.name.range(),format!("{module} was removed in MAPIE 1.0. Import from the current MAPIE modules."));
                }
            }
        }
        AnyNodeRef::ExprAttribute(attr)
            if matches!(attr.attr.as_str(), "MapieRegressor" | "MapieClassifier")
                && !compatibility(checker) =>
        {
            if let Some(expr) = checker.semantic().current_expression()
                && checker.resolves_unambiguously_to_module(expr, "mapie")
                && let Some(path) = checker.semantic().resolve_qualified_name(expr)
                && matches!(
                    path.segments(),
                    ["mapie", "regression", "MapieRegressor"]
                        | ["mapie", "classification", "MapieClassifier"]
                )
            {
                checker.report(&RULE,attr.range(),"MAPIE 1 replaces this class with separate split and cross conformal estimators.");
            }
        }
        AnyNodeRef::ExprCall(call) => calls(checker, call),
        _ => {}
    }
}

fn compatibility(checker: &Checker<'_>) -> bool {
    expected_to_raise(checker)
        || checker
            .semantic()
            .current_statements()
            .any(|stmt| match stmt {
                Stmt::If(branch) => ["__version__", "parse_version", "mapie_version", "MAPIE"]
                    .iter()
                    .any(|s| checker.slice(&*branch.test).contains(s)),
                Stmt::Try(block) => block.handlers.iter().any(|h| {
                    let Some(handler) = h.as_except_handler() else {
                        return false;
                    };
                    handler.type_.as_deref().is_none_or(|ty| {
                        any_over_expr(ty, |e| {
                            matches!(
                                leaf(e),
                                Some(
                                    "ImportError"
                                        | "ModuleNotFoundError"
                                        | "AttributeError"
                                        | "TypeError"
                                        | "ValueError"
                                        | "Exception"
                                )
                            )
                        })
                    })
                }),
                _ => false,
            })
}

fn removed_module(module: &str) -> bool {
    matches!(
        module,
        "mapie.quantile_regression"
            | "mapie.time_series_regression"
            | "mapie.multi_label_classification"
            | "mapie.control_risk"
            | "mapie.conformity_scores.residual_conformity_scores"
            | "mapie.estimator.estimator"
    ) || module.starts_with("mapie.control_risk.")
}

fn imports(checker: &mut Checker<'_>, import: &StmtImportFrom) {
    let Some(module) = &import.module else {
        return;
    };
    let path = module.as_str();
    if !(path == "mapie" || path.starts_with("mapie.")) || compatibility(checker) {
        return;
    }
    let names = || import.names.iter().map(|a| a.name.as_str());
    for name in names() {
        let advice = match name {
            "MapieRegressor" => {
                "Use SplitConformalRegressor, CrossConformalRegressor or JackknifeAfterBootstrapRegressor according to the split strategy."
            }
            "MapieClassifier" => {
                "Use SplitConformalClassifier or CrossConformalClassifier according to the split strategy."
            }
            "MapieQuantileRegressor" => "Use ConformalizedQuantileRegressor from mapie.regression.",
            "MapieTimeSeriesRegressor" => {
                "Use TimeSeriesRegressor from mapie.regression and update instead of partial_fit."
            }
            "MapieCalibrator" => "Use TopLabelCalibrator from mapie.calibration.",
            "MapieMultiLabelClassifier" | "PrecisionRecallController" => {
                "Use MultiLabelClassificationController from mapie.risk_control."
            }
            "MondrianCP" => "Fit one split conformal estimator per group.",
            "ConformityScore"
                if path == "mapie.conformity_scores"
                    || path.starts_with("mapie.conformity_scores.") =>
            {
                "Subclass BaseRegressionScore or BaseClassificationScore."
            }
            _ => continue,
        };
        checker.report(
            RULE.since(if name == "PrecisionRecallController" {
                "1.3"
            } else {
                "1.0"
            }),
            import.range(),
            format!("{name} has been removed from MAPIE. {advice}"),
        );
    }
    if removed_module(path)
        && !names().any(|n| n.starts_with("Mapie") || matches!(n, "MondrianCP" | "ConformityScore"))
    {
        checker.report(&RULE,module.range(),format!("{path} was removed in MAPIE 1.0. Use mapie.regression, mapie.risk_control or mapie.conformity_scores."));
    } else if path == "mapie._typing" && names().all(|n| matches!(n, "ArrayLike" | "NDArray")) {
        // `numpy.typing.ArrayLike` requires NumPy 1.20+ and `NDArray` requires NumPy 1.21+;
        // `mapie._typing` was a compatibility shim for older NumPy.
        let min_numpy: &[u64] = if names().any(|n| n == "NDArray") {
            &[1, 21]
        } else {
            &[1, 20]
        };
        let fix = Fix::safe_edit(Edit::range_replacement(
            "numpy.typing".into(),
            module.range(),
        ));
        checker.report_with_fix(
            RULE.since("1.0").replacement_in("numpy", min_numpy),
            module.range(),
            "Import ArrayLike and NDArray from numpy.typing.",
            fix,
        );
    } else if path == "mapie.metrics" {
        if names().all(|n| {
            matches!(
                n,
                "regression" | "classification" | "calibration" | "uncertainty" | "conditional"
            )
        }) {
            return;
        }
        if let Some(destination) = names().next().and_then(metric_module)
            && names().all(|n| metric_module(n) == Some(destination))
        {
            checker.report_with_fix(
                &RULE,
                module.range(),
                format!("Import these metrics from {destination} in MAPIE 1."),
                Fix::unsafe_edit(Edit::range_replacement(
                    destination.to_owned(),
                    module.range(),
                )),
            );
        } else {
            checker.report(
                &RULE,
                import.range(),
                "Import metrics from their respective submodules and drop the _v2 suffix.",
            );
        }
    } else if path.starts_with("mapie.metrics.")
        && names().any(|n| {
            matches!(
                n,
                "regression_coverage_score_v2" | "classification_coverage_score_v2"
            )
        })
    {
        checker.report(
            &RULE,
            import.range(),
            "The coverage metrics no longer use the _v2 suffix.",
        );
    }
}

fn metric_module(name: &str) -> Option<&'static str> {
    match name {
        "coverage_width_based"
        | "hsic"
        | "regression_coverage_score"
        | "regression_mean_width_score"
        | "regression_mwi_score"
        | "regression_ssc"
        | "regression_ssc_score" => Some("mapie.metrics.regression"),
        "classification_coverage_score"
        | "classification_mean_width_score"
        | "classification_ssc"
        | "classification_ssc_score" => Some("mapie.metrics.classification"),
        "add_jitter"
        | "cumulative_differences"
        | "expected_calibration_error"
        | "kolmogorov_smirnov_cdf"
        | "kolmogorov_smirnov_p_value"
        | "kolmogorov_smirnov_statistic"
        | "kuiper_cdf"
        | "kuiper_p_value"
        | "kuiper_statistic"
        | "length_scale"
        | "sort_xy_by_y"
        | "spiegelhalter_p_value"
        | "spiegelhalter_statistic"
        | "top_label_ece" => Some("mapie.metrics.calibration"),
        _ => None,
    }
}

const SPLIT: &[&str] = &[
    "SplitConformalRegressor",
    "SplitConformalClassifier",
    "ConformalizedQuantileRegressor",
];
const CROSS: &[&str] = &[
    "CrossConformalRegressor",
    "CrossConformalClassifier",
    "JackknifeAfterBootstrapRegressor",
];
const QUANTILE: &str = "CrossConformalizedQuantileRegressor";

fn calls<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let name = member(checker, &call.func);
    let attr = call.func.as_attribute_expr();
    if name.is_none()
        && !attr.is_some_and(|a| {
            matches!(
                a.attr.as_str(),
                "fit"
                    | "fit_conformalize"
                    | "partial_fit"
                    | "predict"
                    | "predict_interval"
                    | "predict_set"
            )
        })
    {
        return;
    }
    if expected_to_raise(checker) {
        return;
    }
    if let Some(name) = name {
        if matches!(
            name,
            "regression_coverage_score" | "regression_mean_width_score"
        ) {
            bounds(checker, call, name);
        } else if matches!(name, "regression_mwi_score" | "coverage_width_based") {
            alpha(checker, call, false);
        } else {
            constructor_options(checker, call, name);
        }
    } else if let Some(method) = attr {
        let receiver = &*method.value;
        match method.attr.as_str() {
            "predict_interval" | "predict_set" => remove_alpha(checker, call),
            "predict" if keyword(call, "alpha").is_some() => {
                if time_series(checker, receiver) {
                    alpha(checker, call, true);
                } else if instance(checker, receiver, SPLIT)
                    || instance(checker, receiver, CROSS)
                    || instance(checker, receiver, &[QUANTILE])
                {
                    remove_alpha(checker, call);
                }
            }
            "fit" if receiver.is_name_expr() && instance(checker, receiver, CROSS) => {
                checker.report_with_fix(
                    &RULE,
                    method.range(),
                    "Cross conformal and jackknife estimators use fit_conformalize in MAPIE 1.",
                    Fix::unsafe_edit(Edit::range_replacement(
                        "fit_conformalize".into(),
                        method.attr.range(),
                    )),
                );
            }
            "partial_fit" if time_series(checker, receiver) => {
                checker.report_with_fix(
                    RULE.since("1.2"),
                    method.range(),
                    "TimeSeriesRegressor.update replaces partial_fit in MAPIE 1.2.",
                    Fix::unsafe_edit(Edit::range_replacement(
                        "update".into(),
                        method.attr.range(),
                    )),
                );
            }
            "fit" | "fit_conformalize" => weights(checker, call, method),
            _ => {}
        }
    }
}

fn constructor_options(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    if SPLIT.contains(&name) || CROSS.contains(&name) || name == QUANTILE {
        alpha(checker, call, true);
    }
    if let Some(cv) = keyword(call, "cv") {
        if SPLIT.contains(&name) {
            checker.report(&RULE,call.range(),"Use prefit=True for a fitted estimator or prefit=False and call fit. This constructor no longer accepts cv.");
        } else if matches!(
            name,
            "CrossConformalRegressor" | "CrossConformalClassifier" | QUANTILE
        ) && cv
            .as_string_literal_expr()
            .is_some_and(|s| matches!(s.value.to_str(), "split" | "prefit"))
        {
            checker.report(
                &RULE,
                call.range(),
                "Use a split conformal estimator for cv='split' or cv='prefit'.",
            );
        }
    }
    let Some(method) = call.arguments.find_keyword("method") else {
        return;
    };
    let value = method
        .value
        .as_string_literal_expr()
        .map(|s| s.value.to_str());
    let (message, fix) = match name {
        "TopLabelCalibrator" => (
            "TopLabelCalibrator no longer takes method.",
            drop_keyword(checker, call, method),
        ),
        "SplitConformalClassifier" | "CrossConformalClassifier" | "SplitConformalRegressor" => {
            let rename = name != "SplitConformalRegressor"
                && matches!(value, Some("lac" | "aps" | "raps" | "top_k"))
                && keyword(call, "conformity_score").is_none()
                && !has_unpacking(call);
            let fix = method.arg.as_ref().filter(|_| rename).map(|k| {
                Fix::unsafe_edit(Edit::range_replacement(
                    "conformity_score".into(),
                    k.range(),
                ))
            });
            ("Choose a conformity_score instead of method.", fix)
        }
        "CrossConformalRegressor" | "JackknifeAfterBootstrapRegressor" | QUANTILE
            if value == Some("naive") =>
        {
            ("The naive method was removed. Use plus or minmax.", None)
        }
        _ => return,
    };
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

fn drop_keyword(checker: &Checker<'_>, call: &ExprCall, kw: &Keyword) -> Option<Fix> {
    remove_keyword_argument(&call.arguments, kw, checker.tokens(), checker.source())
        .map(Fix::unsafe_edit)
}

fn remove_alpha(checker: &mut Checker<'_>, call: &ExprCall) {
    if let Some(kw) = call.arguments.find_keyword("alpha") {
        let fix = drop_keyword(checker, call, kw);
        checker.report_full(
            &RULE,
            RULE.severity,
            kw.range(),
            "Set confidence_level on the constructor and remove alpha from prediction.",
            fix,
        );
    }
}

fn alpha(checker: &mut Checker<'_>, call: &ExprCall, lists: bool) {
    let Some(kw) = call.arguments.find_keyword("alpha") else {
        return;
    };
    let fix = if keyword(call, "confidence_level").is_some() {
        None
    } else {
        complement(kw, lists)
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        kw.range(),
        "MAPIE 1 takes confidence_level instead of alpha. Subtract each miscoverage rate from 1.",
        fix,
    );
}

fn complement(kw: &Keyword, lists: bool) -> Option<Fix> {
    let rename = Edit::range_replacement("confidence_level".into(), kw.arg.as_ref()?.range());
    let values = match &kw.value {
        Expr::List(l)
            if lists && !l.elts.is_empty() && l.elts.iter().all(Expr::is_number_literal_expr) =>
        {
            &*l.elts
        }
        v @ (Expr::NumberLiteral(_) | Expr::Name(_) | Expr::Attribute(_)) => {
            std::slice::from_ref(v)
        }
        _ => return None,
    };
    Some(Fix::unsafe_edits(
        rename,
        values
            .iter()
            .map(|v| Edit::insertion("1 - ".into(), v.start())),
    ))
}

fn weights<'a>(
    checker: &mut Checker<'a>,
    call: &'a ExprCall,
    method: &'a ruff_python_ast::ExprAttribute,
) {
    let Some(kw) = call.arguments.find_keyword("sample_weight") else {
        return;
    };
    if keyword(call, "fit_params").is_some()
        || (method.attr.as_str() == "fit"
            && !instance(checker, &method.value, SPLIT)
            && !time_series(checker, &method.value))
    {
        return;
    }
    let fix = if checker.indexer().comment_ranges().intersects(kw.range())
        || matches!(
            kw.value,
            Expr::Named(_) | Expr::Yield(_) | Expr::YieldFrom(_)
        ) {
        None
    } else {
        let value = checker.slice(&kw.value);
        Some(Fix::unsafe_edit(Edit::range_replacement(
            format!(r#"fit_params={{"sample_weight": {value}}}"#),
            kw.range(),
        )))
    };
    checker.report_full(
        RULE.since(
            if method.attr.as_str() == "fit" && time_series(checker, &method.value) {
                "1.4.1"
            } else {
                "1.0"
            },
        ),
        RULE.severity,
        kw.range(),
        "Pass sample_weight inside the fit_params dictionary.",
        fix,
    );
}

fn bounds(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let args = &call.arguments;
    if !args.keywords.is_empty() || args.args.iter().any(Expr::is_starred_expr) {
        return;
    }
    let (low, high, suffix) = match (name, &*args.args) {
        ("regression_coverage_score", [_, low, high]) => (low, high, ""),
        ("regression_mean_width_score", [low, high]) => (low, high, "[:, :, np.newaxis]"),
        _ => return,
    };
    let fix = stack_bounds(checker, call, low, high, suffix);
    checker.report_full(&RULE,RULE.severity,call.range(),"Pass both interval bounds in a single array and select the coverage or width for one level.",fix);
}

fn stack_bounds(
    checker: &Checker<'_>,
    call: &ExprCall,
    low: &Expr,
    high: &Expr,
    suffix: &str,
) -> Option<Fix> {
    if matches!(low, Expr::Yield(_) | Expr::YieldFrom(_))
        || matches!(high, Expr::Yield(_) | Expr::YieldFrom(_))
        || call
            .arguments
            .args
            .first()
            .is_some_and(|y| matches!(y, Expr::Yield(_) | Expr::YieldFrom(_)))
    {
        return None;
    }
    let semantic = checker.semantic();
    let bid = semantic.lookup_symbol("np").binding_id()?;
    let binding = semantic.binding(bid);
    if binding.as_any_import()?.qualified_name().segments() != ["numpy"]
        || semantic.scopes[binding.scope].get_all("np").count() != 1
        || semantic.scopes[binding.scope].uses_star_imports()
        || semantic.rebinding_scopes(bid).is_some()
        || (binding.scope == semantic.scope_id && binding.start() > call.start())
        || checker.indexer().comment_ranges().intersects(call.range())
    {
        return None;
    }
    let values = format!(
        "np.column_stack([{}, {}]){suffix}",
        checker.slice(low),
        checker.slice(high)
    );
    let prefix = match &*call.arguments.args {
        [y, _, _] => format!("{}, ", checker.slice(y)),
        _ => String::new(),
    };
    let func = checker.slice(&*call.func);
    Some(Fix::unsafe_edit(Edit::range_replacement(
        format!("{func}({prefix}{values})[0]"),
        call.range(),
    )))
}
