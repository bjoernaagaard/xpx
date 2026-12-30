use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{ExprCall, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/toml-without-tomllib",
    name: "toml-without-tomllib",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use the standard library tomllib instead of tomli or toml.load/loads.",
};

const MESSAGE: &str = "The standard library reads TOML. Write import tomllib, and call tomllib.load on a file opened with \"rb\" or tomllib.loads on text.";

pub fn check_stmt(checker: &mut Checker<'_>, stmt: &Stmt) {
    match stmt {
        Stmt::ImportFrom(import_from) if import_from.level == 0 => {
            let Some(module) = &import_from.module else {
                return;
            };
            let name = module.as_str();
            if name != "tomli" && !name.starts_with("tomli.") {
                return;
            }
            if inside_try_or_if(checker) {
                return;
            }
            let fix = (name == "tomli"
                && import_from.names.iter().all(|alias| {
                    matches!(alias.name.as_str(), "load" | "loads" | "TOMLDecodeError")
                }))
            .then(|| {
                Fix::unsafe_edit(Edit::range_replacement(
                    "tomllib".to_owned(),
                    module.range(),
                ))
            });
            checker.report_full(&RULE, RULE.severity, import_from.range(), MESSAGE, fix);
        }
        Stmt::Import(import_stmt) => {
            if let [alias] = import_stmt.names.as_slice()
                && alias.name.as_str() == "tomli"
                && alias.asname.is_some()
            {
                if inside_try_or_if(checker) {
                    return;
                }
                let fix = Fix::unsafe_edit(Edit::range_replacement(
                    "tomllib".to_owned(),
                    alias.name.range(),
                ));
                checker.report_full(
                    &RULE,
                    RULE.severity,
                    import_stmt.range(),
                    MESSAGE,
                    Some(fix),
                );
                return;
            }
            let first_is_tomli = import_stmt.names.first().is_some_and(|a| {
                a.name.as_str() == "tomli" || a.name.as_str().starts_with("tomli.")
            });
            if first_is_tomli && !inside_try_or_if(checker) {
                checker.report(&RULE, import_stmt.range(), MESSAGE);
            }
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
        .any(|stmt| matches!(stmt, Stmt::Try(_) | Stmt::If(_)))
}
