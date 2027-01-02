use ruff_python_ast::{ExprCall, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/toml-without-tomllib",
    name: "toml-without-tomllib",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Use the standard library tomllib instead of tomli or toml.load/loads.",
};

const MESSAGE: &str = "The standard library reads TOML. Write import tomllib, and call tomllib.load on a file opened with \"rb\" or tomllib.loads on text (TOML 1.1 support in tomllib requires Python 3.15+).";

pub fn check_stmt(checker: &mut Checker<'_>, stmt: &Stmt) {
    match stmt {
        Stmt::ImportFrom(import_from) if import_from.level == 0 => {
            let Some(module) = &import_from.module else {
                return;
            };
            let name = module.as_str();
            if (name == "tomli" || name.starts_with("tomli.")) && !inside_try_or_if(checker) {
                checker.report(&RULE, import_from.range(), MESSAGE);
            }
        }
        Stmt::Import(import_stmt)
            if !inside_try_or_if(checker)
                && import_stmt.names.iter().any(|alias| {
                    let name = alias.name.as_str();
                    name == "tomli" || name.starts_with("tomli.")
                }) =>
        {
            checker.report(&RULE, import_stmt.range(), MESSAGE);
        }
        _ => {}
    }
}

pub fn check_call(checker: &mut Checker<'_>, call: &ExprCall) {
    if super::module_member(checker, &call.func, "toml", "load")
        || super::module_member(checker, &call.func, "toml", "loads")
    {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}

fn inside_try_or_if(checker: &Checker<'_>) -> bool {
    checker
        .semantic()
        .current_statements()
        .skip(1)
        .any(|s| matches!(s, Stmt::Try(_) | Stmt::If(_)))
}
