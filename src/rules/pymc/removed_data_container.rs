use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{ExprAttribute, Stmt, StmtImportFrom};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::pymc::is_pymc_root_module;

pub static RULE: RuleMeta = RuleMeta {
    id: "pymc/removed-data-container",
    name: "removed-data-container",
    pack: Pack::Pymc,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Disallow removed `MutableData` and `ConstantData` containers in PyMC 6.",
};

pub fn check_attribute<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
    if !checker.is_rule_enabled(&RULE) || !attr.ctx.is_load() {
        return;
    }

    let name = attr.attr.as_str();
    if !matches!(name, "MutableData" | "ConstantData") || !is_pymc_root_module(checker, &attr.value)
    {
        return;
    }

    let obj = checker.slice(attr.value.as_ref());
    let fix = Fix::unsafe_edit(Edit::range_replacement(
        "Data".to_string(),
        attr.attr.range(),
    ));
    checker.report_with_fix(
        &RULE,
        attr.range(),
        format!(
            "{name} was removed in PyMC 6 and raises AttributeError. Use {obj}.Data(...) instead."
        ),
        fix,
    );
}

pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Stmt::ImportFrom(import_from) = stmt else {
        return;
    };
    if is_removed_data_import(import_from) {
        checker.report(
            &RULE,
            import_from.range(),
            "MutableData and ConstantData were removed in PyMC 6 and raise ImportError. Import Data from pymc instead.",
        );
    }
}

fn is_removed_data_import(import_from: &StmtImportFrom) -> bool {
    if import_from.level != 0 {
        return false;
    }
    let Some(module) = import_from.module.as_deref() else {
        return false;
    };
    if module != "pymc" && !module.starts_with("pymc.") {
        return false;
    }
    import_from
        .names
        .iter()
        .any(|alias| matches!(alias.name.as_str(), "MutableData" | "ConstantData"))
}
