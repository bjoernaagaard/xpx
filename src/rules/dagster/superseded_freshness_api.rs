use ruff_python_ast::{Expr, ExprCall};
use ruff_python_semantic::Scope;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::is_api;

pub static RULE: RuleMeta = RuleMeta {
    id: "dagster/superseded-freshness-api",
    name: "superseded-freshness-api",
    pack: Pack::Dagster,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Adopt top-level `FreshnessPolicy` instead of superseded freshness check factories and `legacy_freshness_policy`.",
};

const LAST_UPDATE_MSG: &str = "`build_last_update_freshness_checks` is superseded; attach `FreshnessPolicy.time_window(...)` or `FreshnessPolicy.cron(...)` directly to your assets instead.";
const TIME_PARTITION_MSG: &str = "`build_time_partition_freshness_checks` is superseded; attach `FreshnessPolicy.time_window(...)` or `FreshnessPolicy.cron(...)` directly to your assets instead.";
const SENSOR_MSG: &str = "`build_sensor_for_freshness_checks` is superseded; use `FreshnessPolicy` on your assets instead, which requires no sensor.";
const LEGACY_POLICY_CLASS_MSG: &str = "`LegacyFreshnessPolicy` is deprecated; attach top-level `FreshnessPolicy` via `freshness_policy=` on `@asset`, `AssetOut`, or `AssetSpec` instead.";
const DEPRECATED_POLICY_CLASS_MSG: &str = "`dagster.deprecated.FreshnessPolicy` is deprecated; attach top-level `FreshnessPolicy` via `freshness_policy=` on `@asset`, `AssetOut`, or `AssetSpec` instead.";
const DIRECT_KWARG_MSG: &str = "`legacy_freshness_policy` is deprecated; pass top-level `FreshnessPolicy` via `freshness_policy=` instead.";
const SOURCE_ASSET_KWARG_MSG: &str = "`legacy_freshness_policy` is deprecated on `SourceAsset`; migrate to `AssetSpec(..., freshness_policy=...)` with top-level `FreshnessPolicy` instead.";
const LOADER_KWARG_MSG: &str = "`legacy_freshness_policy` is deprecated on asset loaders; attach top-level `FreshnessPolicy` via `freshness_policy=` on each asset definition or `AssetSpec` instead.";
const MULTI_ASSET_KWARG_MSG: &str = "`legacy_freshness_policy` is unsupported on `@multi_asset`; attach top-level `FreshnessPolicy` via `freshness_policy=` on each output's `AssetOut` or `AssetSpec` instead.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if !matches!(call.func.as_ref(), Expr::Name(_) | Expr::Attribute(_)) {
        return;
    }
    let sem = checker.semantic();
    if sem.in_annotation()
        || sem.in_type_alias_value()
        || sem.current_scopes().any(Scope::uses_star_imports)
    {
        return;
    }
    let Some(qn) = sem.resolve_qualified_name(&call.func) else {
        return;
    };
    let segments = qn.segments();
    if let Some(message) = legacy_kwarg_message(segments) {
        if let Some(kw) = call.arguments.find_keyword("legacy_freshness_policy")
            && !kw.value.is_none_literal_expr()
            && is_api(checker, &call.func, segments)
        {
            checker.report(&RULE, kw.range(), message);
        }
        return;
    }
    let (message, is_ctor) = match segments {
        ["dagster", "build_last_update_freshness_checks"] => (LAST_UPDATE_MSG, false),
        ["dagster", "build_time_partition_freshness_checks"] => (TIME_PARTITION_MSG, false),
        ["dagster", "build_sensor_for_freshness_checks"] => (SENSOR_MSG, false),
        ["dagster", "LegacyFreshnessPolicy"] => (LEGACY_POLICY_CLASS_MSG, true),
        ["dagster", "deprecated", "FreshnessPolicy"] => (DEPRECATED_POLICY_CLASS_MSG, true),
        _ => return,
    };
    if (!is_ctor || !is_in_reported_legacy_kwarg(checker, call))
        && is_api(checker, &call.func, segments)
    {
        checker.report(&RULE, call.range(), message);
    }
}

fn legacy_kwarg_message(segments: &[&str]) -> Option<&'static str> {
    match segments {
        ["dagster", "asset" | "AssetOut"] => Some(DIRECT_KWARG_MSG),
        ["dagster", "SourceAsset"] => Some(SOURCE_ASSET_KWARG_MSG),
        [
            "dagster",
            "load_assets_from_modules"
            | "load_assets_from_current_module"
            | "load_assets_from_package_module"
            | "load_assets_from_package_name",
        ] => Some(LOADER_KWARG_MSG),
        ["dagster", "multi_asset"] => Some(MULTI_ASSET_KWARG_MSG),
        _ => None,
    }
}

fn is_in_reported_legacy_kwarg(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let sem = checker.semantic();
    let Some(Expr::Call(parent)) = sem.current_expression_parent() else {
        return false;
    };
    let Some(kw) = parent.arguments.find_keyword("legacy_freshness_policy") else {
        return false;
    };
    if kw.value.range() != call.range() {
        return false;
    }
    let Some(qn) = sem.resolve_qualified_name(&parent.func) else {
        return false;
    };
    legacy_kwarg_message(qn.segments()).is_some() && is_api(checker, &parent.func, qn.segments())
}
