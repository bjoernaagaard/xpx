use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::append_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{is_test_path, lists_every_argument};

pub static RULE: RuleMeta = RuleMeta {
    id: "tslearn/kmeans-unseeded-random-state",
    name: "kmeans-unseeded-random-state",
    pack: Pack::Tslearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Seed tslearn clustering to make results reproducible.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, name: &str) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let args = &call.arguments;
    let pos = match name {
        "KShape" => 5,
        "KernelKMeans" => 9,
        "TimeSeriesKMeans" => 10,
        _ => usize::MAX,
    };
    if args.find_argument_value("random_state", pos).is_some()
        || !lists_every_argument(args)
        || is_test_path(checker.path())
    {
        return;
    }
    let fix = append_argument(checker, args, "random_state=0");
    let message = format!(
        "{name} without random_state= initializes cluster centroids from the global NumPy RNG and changes assignments across runs. Pass random_state= (for example random_state=0) for reproducible clustering."
    );
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}
