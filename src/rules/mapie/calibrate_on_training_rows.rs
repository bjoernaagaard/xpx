use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::keyword_value;
use ruff_python_semantic::Imported;

use super::{member, previous_calls};
use ruff_python_ast::{Expr, ExprCall, helpers::any_over_expr};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "mapie/calibrate-on-training-rows",
    name: "calibrate-on-training-rows",
    pack: Pack::Mapie,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Calibrate on data held out from training.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let (Some(attr), Some(rows)) = (call.func.as_attribute_expr(), call.arguments.args.first())
    else {
        return;
    };
    let text = checker.slice(rows).to_ascii_lowercase();
    let training = text.contains("training")
        || text
            .split(|c: char| !c.is_ascii_alphabetic())
            .any(|part| matches!(part, "train" | "trn" | "tr" | "fit"));
    let named = training
        && !["conf", "calib", "val", "hold", "test", "res", "=", "["]
            .iter()
            .any(|s| text.contains(s))
        && !text.split('_').any(|s| s == "cal");
    let message = match attr.attr.as_str() {
        "conformalize" if named => {
            "Conformalize on held-out rows. Training errors underestimate errors on new data."
        }
        "conformalize"
            if !training
                && rows.is_name_expr()
                && !matches!(checker.slice(&*attr.value), "self" | "cls")
                && fitted(checker, call, rows) =>
        {
            "A model was fitted on these rows. Use separate conformalization data that no model or search has seen."
        }
        "calibrate" if named && controller(checker, &attr.value) => {
            "Calibrate the risk controller on held-out rows to avoid overestimating performance."
        }
        "fit" if named && prefit(checker, &attr.value) => {
            "With cv='prefit', fit the calibrator on rows the estimator has not seen."
        }
        _ => return,
    };
    checker.report(&RULE, call.range(), message);
}

fn fitted(checker: &Checker<'_>, call: &ExprCall, rows: &Expr) -> bool {
    let fit = |e: &Expr| {
        e.as_call_expr().is_some_and(|c| {
            c.func
                .as_attribute_expr()
                .is_some_and(|a| a.attr.as_str() == "fit")
                && c.arguments.args.len() >= 2
                && checker.slice(&c.arguments.args[0]) == checker.slice(rows)
        })
    };
    any_over_expr(&call.func, fit) || previous_calls(checker, rows, fit)
}

fn prefit<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    let matches = |e: &'a Expr| {
        e.as_call_expr().is_some_and(|c| {
            matches!(
                member(checker, &c.func),
                Some("TopLabelCalibrator" | "VennAbersCalibrator")
            ) && keyword_value(c, "cv")
                .and_then(Expr::as_string_literal_expr)
                .is_some_and(|s| s.value.to_str() == "prefit")
        })
    };
    matches(expr) || checker.all_assignments_match(expr, matches)
}

fn controller<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    let is_controller = |name: &str| {
        matches!(
            name,
            "BinaryClassificationController"
                | "MultiLabelClassificationController"
                | "MultiClassificationLTTController"
                | "SemanticSegmentationController"
        )
    };
    let is_new = |e: &'a Expr| {
        e.as_call_expr()
            .and_then(|c| member(checker, &c.func))
            .is_some_and(is_controller)
    };
    if is_new(expr) || checker.all_assignments_match(expr, is_new) {
        return true;
    }
    checker.semantic().current_scopes().any(|scope| {
        scope.binding_ids().any(|id| {
            let binding = checker.semantic().binding(id);
            let Some(import) = binding.as_any_import() else {
                return false;
            };
            matches!(import.qualified_name().segments(), ["mapie", .., name] if is_controller(name))
        })
    })
}
