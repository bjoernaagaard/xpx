use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_python_semantic::Imported;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::edits::append_non_generator_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::lists_every_argument;

pub static RULE: RuleMeta = RuleMeta {
    id: "xgboost/cv-shuffled-time-series",
    name: "cv-shuffled-time-series",
    pack: Pack::Xgboost,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid shuffled XGBoost validation in modules using time-series splitters.",
};

const MESSAGE: &str = "xgboost.cv defaults to shuffle=True, mixing future rows into training folds on time-ordered data. Pass folds= from a forward time-series splitter (or shuffle=False).";

// Follow the semantic model's import references once per module. A splitter
// imported after a cv call still supplies the same module-wide evidence.
pub fn check(checker: &mut Checker<'_>) {
    let semantic = checker.semantic();
    let mut time_series = None;
    let mut calls = Vec::new();
    for binding in semantic.bindings.iter() {
        let Some(import) = binding.as_any_import() else {
            continue;
        };
        let path = import.qualified_name().segments();
        match path {
            ["sklearn" | "sklego" | "skfolio" | "mlxtend", ..] if time_series.is_none() => {
                time_series = if path.last().is_some_and(|s| splitter(s)) {
                    Some(binding.range())
                } else {
                    binding.references().find_map(|id| {
                        let node = semantic.reference(id).expression_id()?;
                        semantic
                            .expressions(node)
                            .skip(1)
                            .map_while(Expr::as_attribute_expr)
                            .find(|attr| splitter(attr.attr.as_str()))
                            .map(Ranged::range)
                    })
                };
            }
            ["xgboost", ..] => {
                for id in binding.references() {
                    let reference = semantic.reference(id);
                    let Some(node) = reference.expression_id() else {
                        continue;
                    };
                    let Some(call) = semantic
                        .expressions(node)
                        .skip(1)
                        .find(|e| !e.is_attribute_expr())
                        .and_then(Expr::as_call_expr)
                    else {
                        continue;
                    };
                    if call.func.range().contains_range(reference.range())
                        && checker.with_eval_scope(reference.scope_id(), || {
                            super::is_xgboost_symbol(checker, &call.func, "cv")
                        })
                    {
                        calls.push(call);
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(splitter_range) = time_series {
        calls.sort_unstable_by_key(Ranged::start);
        for call in calls {
            check_cv(checker, call, splitter_range);
        }
    }
}

fn splitter(name: &str) -> bool {
    matches!(
        name,
        "TimeSeriesSplit"
            | "TimeGapSplit"
            | "GroupTimeSeriesSplit"
            | "WalkForward"
            | "CombinatorialPurgedCV"
    )
}

fn check_cv(checker: &mut Checker<'_>, call: &ExprCall, splitter_range: ruff_text_size::TextRange) {
    let args = &call.arguments;
    if !lists_every_argument(args) || args.find_argument_value("folds", 5).is_some() {
        return;
    }
    let edit = if let Some(shuffle) = args.find_keyword("shuffle") {
        if !matches!(&shuffle.value, Expr::BooleanLiteral(b) if b.value) {
            return;
        }
        Some(Edit::range_replacement(
            "False".into(),
            shuffle.value.range(),
        ))
    } else {
        append_non_generator_argument(checker, &call.arguments, "shuffle=False")
    };
    checker.report_fact(
        &RULE,
        call.range(),
        MESSAGE,
        edit.map(Fix::unsafe_edit),
        Evidence::note(
            splitter_range,
            "Time-series splitter imported or referenced in this module",
        ),
    );
}
