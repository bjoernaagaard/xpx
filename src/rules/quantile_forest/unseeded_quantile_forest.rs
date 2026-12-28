use std::path::{Component, Path};

use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::quantile_forest::append_keyword;

pub static RULE: RuleMeta = RuleMeta {
    id: "quantile_forest/unseeded-quantile-forest",
    name: "unseeded-quantile-forest",
    pack: Pack::QuantileForest,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Require an explicit `random_state=` on quantile forest regressors.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, ctor: &str) {
    if !checker.is_rule_enabled(&RULE) || is_ignored_test_path(checker.path()) {
        return;
    }

    if call.arguments.find_keyword("random_state").is_some()
        || call.arguments.args.iter().any(Expr::is_starred_expr)
        || call.arguments.keywords.iter().any(|kw| kw.arg.is_none())
    {
        return;
    }

    let message = format!(
        "{ctor} without random_state= draws different trees and leaf subsamples on every run. Pass random_state= (for example random_state=0) for reproducible quantile predictions."
    );
    if let Some(edit) = append_keyword(checker, &call.arguments, "random_state=0") {
        checker.report_with_fix(&RULE, call.range(), message, Fix::unsafe_edit(edit));
    } else {
        checker.report(&RULE, call.range(), message);
    }
}

fn is_ignored_test_path(path: &Path) -> bool {
    if path
        .components()
        .any(|component| matches!(component, Component::Normal(name) if name == "tests"))
    {
        return true;
    }
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let is_py = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("py"));
    file_name == "conftest.py"
        || (is_py && file_name.starts_with("test_"))
        || file_name.ends_with("_test.py")
}
