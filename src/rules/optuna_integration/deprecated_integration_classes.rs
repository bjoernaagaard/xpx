use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::ensure_import;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "optuna_integration/deprecated-integration-classes",
    name: "deprecated-integration-classes",
    pack: Pack::OptunaIntegration,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Flag deprecated optuna_integration samplers, callbacks, and hooks scheduled for removal in Optuna 6.0.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, member: &str) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    if member == "PyCmaSampler" {
        let message = format!(
            "{member} is deprecated in optuna-integration and scheduled for removal in Optuna 6.0. Migrate to the replacement integration or log trials directly."
        );
        let rename = Edit::range_replacement(
            "optuna.samplers.CmaEsSampler".to_string(),
            call.func.range(),
        );
        let fix = match ensure_import(checker, "optuna", None) {
            Some(import_edit) => Fix::unsafe_edits(rename, [import_edit]),
            None => Fix::unsafe_edit(rename),
        };
        checker.report_with_fix(&RULE, call.range(), message, fix);
        return;
    }

    if matches!(
        member,
        "MLflowCallback"
            | "WeightsAndBiasesCallback"
            | "TensorBoardCallback"
            | "CometCallback"
            | "TrackioCallback"
            | "TensorFlowPruningHook"
    ) {
        let message = format!(
            "{member} is deprecated in optuna-integration and scheduled for removal in Optuna 6.0. Migrate to the replacement integration or log trials directly."
        );
        checker.report(&RULE, call.range(), message);
    }
}
