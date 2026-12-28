use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{expected_to_raise, has_unpacking, instance, leaf, member, time_series};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{AnyNodeRef, Expr, ExprCall};
use ruff_text_size::{Ranged, TextRange};

pub static RULE: RuleMeta = RuleMeta {
    id: "mapie/deprecated-in-mapie",
    name: "deprecated-in-mapie",
    pack: Pack::Mapie,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace deprecated MAPIE classes and prediction keywords.",
};

pub fn check<'a>(checker: &mut Checker<'a>, node: AnyNodeRef<'a>) {
    match node {
        AnyNodeRef::StmtImportFrom(import)
            if import.level == 0
                && import
                    .module
                    .as_deref()
                    .is_some_and(|s| s == "mapie" || s.starts_with("mapie.")) =>
        {
            for alias in &import.names {
                if alias.name.as_str() == "BinaryClassificationRisk" && !expected_to_raise(checker)
                {
                    // `BinaryClassificationRisk` is a subclass of `BinaryRisk` in MAPIE 1.4, so
                    // renaming an import (even aliased) can change `isinstance(..., Old)` checks
                    // or `__all__`. Keep import renames unsafe.
                    risk(checker, alias.name.range(), false);
                }
            }
        }
        AnyNodeRef::ExprCall(call) => keywords(checker, call),
        _ => {
            if let Some(expr) = checker.semantic().current_expression()
                && leaf(expr) == Some("BinaryClassificationRisk")
                && member(checker, expr) == Some("BinaryClassificationRisk")
                && !expected_to_raise(checker)
            {
                let is_direct_call = matches!(
                    checker.semantic().current_expression_parent(),
                    Some(Expr::Call(call)) if std::ptr::eq(call.func.as_ref(), expr)
                );
                let (range, promotable) = match expr.as_attribute_expr() {
                    Some(a) => (a.attr.range(), a.ctx.is_load() && is_direct_call),
                    None => (expr.range(), false),
                };
                risk(checker, range, promotable);
            }
        }
    }
}

fn risk(checker: &mut Checker<'_>, range: TextRange, promotable: bool) {
    let edit = Edit::range_replacement("BinaryRisk".to_owned(), range);
    let fix = if promotable {
        checker.version_gated_edit("mapie", &[1, 4], edit)
    } else {
        Fix::unsafe_edit(edit)
    };
    checker.report_with_fix(
        &RULE,
        range,
        "BinaryClassificationRisk is deprecated since MAPIE 1.4. Use BinaryRisk.",
        fix,
    );
}

fn keywords<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Some(attr) = call.func.as_attribute_expr() else {
        return;
    };
    let method = attr.attr.as_str();
    if !matches!(method, "predict" | "predict_interval" | "update")
        || call.arguments.keywords.is_empty()
        || expected_to_raise(checker)
    {
        return;
    }
    for kw in &call.arguments.keywords {
        let Some(name) = &kw.arg else {
            continue;
        };
        if method == "update" {
            if matches!(
                name.as_str(),
                "gamma" | "confidence_level" | "optimize_beta"
            ) && time_series(checker, &attr.value)
            {
                checker.report(&RULE,kw.range(),format!("TimeSeriesRegressor.update ignores {name}. Call adapt_conformal_inference to adapt the level."));
            }
        } else if name.as_str() == "aggregate_predictions"
            || (name.as_str() == "ensemble"
                && instance(checker, &attr.value, &["JackknifeAfterBootstrapRegressor"]))
        {
            let proven_receiver = name.as_str() == "ensemble"
                || instance(
                    checker,
                    &attr.value,
                    &[
                        "CrossConformalRegressor",
                        "JackknifeAfterBootstrapRegressor",
                    ],
                );
            let positional_safe = !call
                .arguments
                .args
                .iter()
                .any(ruff_python_ast::Expr::is_starred_expr)
                && call.arguments.args.len() <= 1;
            let fix = call
                .arguments
                .find_keyword("aggregate_point_predictions")
                .is_none()
                .then(|| {
                    let edit = Edit::range_replacement(
                        "aggregate_point_predictions".to_owned(),
                        name.range(),
                    );
                    if !has_unpacking(call) && proven_receiver && positional_safe {
                        checker.version_gated_edit("mapie", &[1, 4, 1], edit)
                    } else {
                        Fix::unsafe_edit(edit)
                    }
                });
            checker.report_full(
                &RULE,
                RULE.severity,
                name.range(),
                format!("{name} is deprecated since MAPIE 1.4.1. Use aggregate_point_predictions."),
                fix,
            );
        }
    }
}
