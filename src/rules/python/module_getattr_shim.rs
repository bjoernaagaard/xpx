use ruff_python_ast::{Expr, StmtFunctionDef, helpers::any_over_body};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{is_test_path, last_identifier};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/module-getattr-shim",
    name: "module-getattr-shim",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Export canonical symbols instead of hiding aliases behind module __getattr__.",
};

pub fn check(checker: &mut Checker<'_>, func: &StmtFunctionDef) {
    let path = checker.path();
    if !checker.semantic().at_top_level()
        || !func.decorator_list.is_empty()
        || is_test_path(path)
        || path.components().any(|c| c.as_os_str() == "test")
    {
        return;
    }
    let message = if path.file_name().is_some_and(|s| s == "__init__.py") {
        if !any_over_body(&func.body, |e| match e {
            Expr::Call(call) => last_identifier(&call.func) == Some("warn"),
            _ => super::deprecation_category(e),
        }) {
            return;
        }
        "This package __init__.py __getattr__ emits a deprecation warning for a legacy attribute alias. Migrate callers to the canonical import path and delete this shim."
    } else {
        "Module-level __getattr__ hides dynamic aliases from static imports and search. Export canonical symbols directly and delete this shim."
    };
    checker.report(&RULE, func.range(), message);
}
