use std::path::{Component, Path};

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::model_diagnostics::{append_keyword, has_keyword_unpacking};

pub static RULE: RuleMeta = RuleMeta {
    id: "model_diagnostics/unseeded-stochastic-diagnostics",
    name: "unseeded-stochastic-diagnostics",
    pack: Pack::ModelDiagnostics,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Require an explicit `rng=` seed on stochastic `model_diagnostics` functions.",
};

const NONE_MESSAGE: &str = "rng=None draws unseeded random permutations or subsamples in model_diagnostics and changes results across runs. Pass rng=0 (or a seeded numpy.random.Generator).";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, func_name: &str) {
    if !checker.is_rule_enabled(&RULE) || is_ignored_test_path(checker.path()) {
        return;
    }

    if let Some(rng_kw) = call.arguments.find_keyword("rng") {
        if rng_kw.value.is_none_literal_expr() {
            let edit = Edit::range_replacement("0".to_string(), rng_kw.value.range());
            checker.report_with_fix(&RULE, rng_kw.range(), NONE_MESSAGE, Fix::unsafe_edit(edit));
        }
        return;
    }

    if call.arguments.find_keyword("random_state").is_some()
        || has_keyword_unpacking(&call.arguments)
        || call.arguments.args.iter().any(Expr::is_starred_expr)
    {
        return;
    }

    let message = format!(
        "{func_name} without a fixed rng= draws unseeded random permutations or subsamples and changes results across runs. Pass rng=0 (or a seeded numpy.random.Generator)."
    );
    if let Some(edit) = append_keyword(checker, &call.arguments, "rng=0") {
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
