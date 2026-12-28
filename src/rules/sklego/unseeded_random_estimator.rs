use std::path::Path;

use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use super::{append_keyword, has_unpacking};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/unseeded-random-estimator",
    name: "unseeded-random-estimator",
    pack: Pack::Sklego,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Seed RandomRegressor and RandomAdder for repeatable results.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let args = &call.arguments;
    if args.args.len() > 1
        || args.find_keyword("random_state").is_some()
        || has_unpacking(args)
        || is_test_path(checker.path())
    {
        return;
    }
    let message = format!(
        "{name} without random_state draws new numbers on every call, so two calls on one fitted object gave different results. Pass random_state= to make the run repeatable."
    );
    let fix = append_keyword(checker, args, "random_state=0").map(Fix::unsafe_edit);
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

fn is_test_path(path: &Path) -> bool {
    path.iter().any(|part| part == "tests")
        || path
            .file_name()
            .and_then(|file| file.to_str())
            .and_then(|file| file.strip_suffix(".py"))
            .is_some_and(|stem| {
                stem == "conftest" || stem.starts_with("test_") || stem.ends_with("_test")
            })
}
