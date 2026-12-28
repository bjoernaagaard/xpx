use crate::edits::remove_keyword_argument;
use crate::rules::pandas::lists_every_argument;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "tslearn/kmeans-metric-params-mismatch",
    name: "kmeans-metric-params-mismatch",
    pack: Pack::Tslearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Match TimeSeriesKMeans metric parameters to the chosen metric.",
};

const MESSAGE: &str = "TimeSeriesKMeans only forwards metric_params={\"gamma\": ...} when metric=\"softdtw\" (passing gamma with metric=\"dtw\" raises TypeError, and metric_params is ignored when metric=\"euclidean\").";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(params) = super::non_none(call, "metric_params") else {
        return;
    };
    let args = &call.arguments;
    let metric = args.find_keyword("metric");
    let edit = match metric.map(|kw| checker.slice(&kw.value)) {
        Some("'dtw'" | "\"dtw\"") => {
            let Some(dict) = params.value.as_dict_expr() else {
                return;
            };
            if !dict
                .iter_keys()
                .flatten()
                .any(|key| matches!(checker.slice(key), "'gamma'" | "\"gamma\""))
            {
                return;
            }
            metric.map(|kw| Edit::range_replacement("\"softdtw\"".to_owned(), kw.value.range()))
        }
        None if args.args.len() >= 5 || !lists_every_argument(args) => return,
        None | Some("'euclidean'" | "\"euclidean\"") => {
            remove_keyword_argument(args, params, checker.tokens(), checker.source())
        }
        _ => return,
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        MESSAGE,
        edit.map(Fix::unsafe_edit),
    );
}
