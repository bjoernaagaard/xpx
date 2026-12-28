use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::{append_keyword, is_option, keyword_value};
use crate::rules::linearmodels::{expected_to_raise, has_unpacking, is_model};

pub static RULE: RuleMeta = RuleMeta {
    id: "linearmodels/clustered-without-clusters",
    name: "clustered-without-clusters",
    pack: Pack::Linearmodels,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Give a clustered covariance the groups to cluster by.",
};

const PANEL_MODELS: &[&str] = &[
    "PanelOLS",
    "PooledOLS",
    "RandomEffects",
    "FirstDifferenceOLS",
];
const MODELS_WITH_CLUSTERS: &[&str] = &["OLS", "IV2SLS", "IVLIML", "AbsorbingLS", "SUR", "IV3SLS"];
const MODELS_THAT_RAISE: &[&str] = &["IVGMM", "IVGMMCUE", "IVJIVE"];

const PANEL_MESSAGE: &str = "For linearmodels PanelOLS, PooledOLS, RandomEffects and FirstDifferenceOLS, cov_type=\"clustered\" with no cluster_entity, cluster_time or clusters puts each observation in a cluster of its own, which is the robust covariance. PanelOLS on the wage panel gave the standard error 0.0413, the same as cov_type=\"robust\", against 0.0494 with cluster_entity=True. Add cluster_entity=True to cluster by entity.";
const CLUSTERS_MESSAGE: &str = "For linearmodels OLS, IV2SLS, IVLIML, AbsorbingLS, SUR and IV3SLS, cov_type=\"clustered\" with no clusters puts each observation in a cluster of its own, which is the robust covariance. IV2SLS on the mroz data gave the standard error 0.4277, the same as cov_type=\"robust\". Pass clusters= with the group of each observation.";
const RAISES_MESSAGE: &str = "In linearmodels, IVGMM, IVGMMCUE and IVJIVE require clusters for cov_type=\"clustered\", and without them fit raises TypeError. Pass clusters= with the group of each observation.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, model: &'a Expr) {
    if !keyword_value(call, "cov_type")
        .is_some_and(|value| is_option(value, &["clustered", "one-way"]))
        || ["cluster_entity", "cluster_time", "clusters"]
            .iter()
            .any(|name| call.arguments.find_keyword(name).is_some())
        || has_unpacking(&call.arguments)
        || !checker.is_rule_enabled(&RULE)
    {
        return;
    }
    if is_model(checker, model, PANEL_MODELS) {
        let fix = append_keyword(checker, &call.arguments, "cluster_entity=True");
        checker.report_full(
            &RULE,
            RULE.severity,
            call.range(),
            PANEL_MESSAGE,
            fix.map(Fix::unsafe_edit),
        );
    } else if is_model(checker, model, MODELS_WITH_CLUSTERS) {
        checker.report(&RULE, call.range(), CLUSTERS_MESSAGE);
    } else if is_model(checker, model, MODELS_THAT_RAISE) && !expected_to_raise(checker) {
        checker.report(&RULE, call.range(), RAISES_MESSAGE);
    }
}
