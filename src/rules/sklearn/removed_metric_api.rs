use super::{curve_kwargs, has_unpacking, import_member, member, plot_arg, remove, rename, string};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Keyword, StmtImportFrom};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/removed-metric-api",
    name: "removed-metric-api",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Mixed,
    summary: "Replace removed metric APIs and display arguments.",
};

const SCORERS: &str =
    "SCORERS was removed. Use get_scorer_names() for the names and get_scorer(name) for a scorer.";
const JACCARD: &str = "jaccard_similarity_score was removed. Use jaccard_score with average= for more than two classes.";

fn display(name: &str) -> Option<&'static str> {
    match name {
        "plot_confusion_matrix" => Some("ConfusionMatrixDisplay"),
        "plot_roc_curve" => Some("RocCurveDisplay"),
        "plot_precision_recall_curve" => Some("PrecisionRecallDisplay"),
        "plot_det_curve" => Some("DetCurveDisplay"),
        _ => None,
    }
}

pub fn check_import(checker: &mut Checker<'_>, import: &StmtImportFrom) {
    if import.level != 0
        || !matches!(
            import.module.as_deref(),
            Some("sklearn.metrics" | "sklearn.metrics.scorer")
        )
    {
        return;
    }
    if import.names.iter().any(|a| a.name.as_str() == "SCORERS") {
        checker.report(&RULE, import.range(), SCORERS);
    }
    if import.module.as_deref() != Some("sklearn.metrics") {
        return;
    }
    if import
        .names
        .iter()
        .any(|a| a.name.as_str() == "jaccard_similarity_score")
    {
        checker.report(&RULE, import.range(), JACCARD);
    }
    if let Some(class) = import.names.iter().find_map(|a| display(&a.name)) {
        checker.report(
            RULE.since("1.0"),
            import.range(),
            format!("This plotting function was removed. Use {class}.from_estimator(model, X, y)."),
        );
    }
}

pub fn check(checker: &mut Checker<'_>, expr: &Expr) {
    match expr {
        Expr::Attribute(attr) if attr.ctx.is_load() => match member(checker, expr, "metrics") {
            Some("SCORERS") => checker.report(&RULE, expr.range(), SCORERS),
            Some("jaccard_similarity_score") => checker.report(&RULE, expr.range(), JACCARD),
            Some(name) => {
                if let Some(class) = display(name) {
                    let replacement = format!("{class}.from_estimator");
                    checker.report_with_fix(
                        RULE.since("1.0"),
                        expr.range(),
                        format!("{name} was removed. Use {replacement}."),
                        Fix::unsafe_edit(Edit::range_replacement(replacement, attr.attr.range())),
                    );
                }
            }
            None => {}
        },
        Expr::Call(call) if !call.arguments.keywords.is_empty() => {
            match member(checker, &call.func, "metrics") {
                Some(name @ ("mean_squared_error" | "mean_squared_log_error")) => {
                    if let Some(kw) = call.arguments.find_keyword("squared") {
                        let fix = squared(checker, call, kw, name);
                        checker.report_full(
                            RULE.since("1.4"),
                            RULE.severity,
                            call.range(),
                            format!("{name} no longer takes squared=. Use root_{name} for the root or drop squared=True."),
                            fix,
                        );
                    }
                }
                Some("log_loss") => {
                    if let Some(kw) = call.arguments.find_keyword("eps") {
                        let fix = remove(checker, call, kw).map(|edit| {
                            if string(kw) == Some("auto") {
                                Fix::safe_edit(edit)
                            } else {
                                Fix::unsafe_edit(edit)
                            }
                        });
                        checker.report_full(
                            &RULE,
                            RULE.severity,
                            call.range(),
                            "Drop eps=. log_loss clips probabilities itself.",
                            fix,
                        );
                    }
                }
                Some("make_scorer") => scorer(checker, call),
                Some("RocCurveDisplay") => renamed(checker, call, "estimator_name", "name", None),
                _ => roc(checker, call),
            }
        }
        _ => {}
    }
}

fn squared(checker: &Checker<'_>, call: &ExprCall, kw: &Keyword, name: &str) -> Option<Fix> {
    if has_unpacking(call) {
        return None;
    }
    let Expr::BooleanLiteral(value) = &kw.value else {
        return None;
    };
    let drop = remove(checker, call, kw)?;
    if value.value {
        return Some(Fix::safe_edit(drop));
    }
    let root = format!("root_{name}");
    let mut edits = vec![drop];
    let range = match &*call.func {
        Expr::Name(n) => {
            edits.extend(import_member(
                checker,
                "sklearn.metrics",
                &root,
                call.start(),
            )?);
            n.range()
        }
        Expr::Attribute(a) => a.attr.range(),
        _ => return None,
    };
    Some(Fix::unsafe_edits(
        Edit::range_replacement(root, range),
        edits,
    ))
}

fn scorer(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    if args.find_keyword("squared").is_some()
        && args.args.first().is_some_and(|metric| {
            matches!(
                member(checker, metric, "metrics"),
                Some("mean_squared_error" | "mean_squared_log_error")
            )
        })
    {
        checker.report(
            RULE.since("1.4"),
            call.range(),
            "make_scorer passes squared= to a metric that no longer accepts it. Use a root error scorer instead.",
        );
    }
    for (name, method, other) in [
        ("needs_proba", r#""predict_proba""#, "needs_threshold"),
        (
            "needs_threshold",
            r#"("decision_function", "predict_proba")"#,
            "needs_proba",
        ),
    ] {
        let Some(kw) = args.find_keyword(name) else {
            continue;
        };
        let fix = if has_unpacking(call) || args.find_keyword("response_method").is_some() {
            None
        } else {
            match &kw.value {
                Expr::BooleanLiteral(b) if !b.value => {
                    remove(checker, call, kw).map(Fix::safe_edit)
                }
                Expr::BooleanLiteral(_)
                    if args.find_keyword(other).is_none() && checker.can_insert_quoted_string() =>
                {
                    let edit =
                        Edit::range_replacement(format!("response_method={method}"), kw.range());
                    Some(
                        if checker.indexer().comment_ranges().intersects(kw.range()) {
                            Fix::unsafe_edit(edit)
                        } else {
                            Fix::safe_edit(edit)
                        },
                    )
                }
                _ => None,
            }
        };
        let variant = RULE.since("1.4");
        let variant = if matches!(&kw.value, Expr::BooleanLiteral(b) if b.value) {
            variant.replacement(&[1, 4])
        } else {
            variant
        };
        checker.report_full(
            variant,
            RULE.severity,
            call.range(),
            format!("make_scorer passes {name}= to the metric. Drop it or use response_method={method} when true."),
            fix,
        );
    }
}

fn renamed(
    checker: &mut Checker<'_>,
    call: &ExprCall,
    old: &str,
    new: &str,
    max_positional: Option<usize>,
) {
    if let Some(kw) = call.arguments.find_keyword(old) {
        let fix = rename(call, kw, new, max_positional);
        checker.report_full(
            RULE.since("1.7").replacement(&[1, 7]),
            RULE.severity,
            call.range(),
            format!("RocCurveDisplay no longer takes {old}=. Pass {new}= instead."),
            fix,
        );
    }
}

fn roc_plot_arg(kw: &Keyword) -> bool {
    plot_arg(kw)
        && !matches!(
            kw.arg.as_deref(),
            Some("chance_level_kwargs" | "cv_results")
        )
}

fn roc(checker: &mut Checker<'_>, call: &ExprCall) {
    let Expr::Attribute(m) = &*call.func else {
        return;
    };
    let class = match (m.attr.as_str(), &*m.value) {
        ("from_estimator" | "from_predictions" | "from_cv_results", class) => class,
        ("plot", Expr::Call(ctor)) => &ctor.func,
        _ => return,
    };
    if member(checker, class, "metrics") != Some("RocCurveDisplay") {
        return;
    }
    if m.attr.as_str() == "from_predictions" {
        renamed(checker, call, "y_pred", "y_score", Some(1));
    }
    if call.arguments.keywords.iter().any(roc_plot_arg) {
        let fix = if call.arguments.find_keyword("label").is_some() {
            None
        } else {
            // `from_cv_results` never accepted forwarded matplotlib kwargs and stays Unsafe.
            curve_kwargs(
                checker,
                call,
                roc_plot_arg,
                m.attr.as_str() != "from_cv_results",
            )
        };
        checker.report_full(
            RULE.since("1.7").replacement(&[1, 7]),
            RULE.severity,
            call.range(),
            "RocCurveDisplay no longer forwards matplotlib arguments. Use name= for the legend label and curve_kwargs= for style.",
            fix,
        );
    }
}
