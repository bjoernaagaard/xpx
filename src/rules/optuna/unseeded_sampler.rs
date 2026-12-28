use std::path::{Component, Path};

use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::optuna::append_keyword_edit;

pub static RULE: RuleMeta = RuleMeta {
    id: "optuna/unseeded-sampler",
    name: "unseeded-sampler",
    pack: Pack::Optuna,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Require an explicit `seed=` on stochastic Optuna samplers.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, sampler: &str) {
    if !checker.is_rule_enabled(&RULE) || is_ignored_test_path(checker.path()) {
        return;
    }

    if call.arguments.find_keyword("seed").is_some()
        || call.arguments.args.iter().any(Expr::is_starred_expr)
        || call.arguments.keywords.iter().any(|kw| kw.arg.is_none())
    {
        return;
    }

    let message = format!(
        "{sampler} without seed= draws different trial sequences on every run. Pass seed= (for example seed=0) so hyperparameter optimization is reproducible."
    );
    if let Some(edit) = append_keyword_edit(checker, &call.arguments, "seed=0") {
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
