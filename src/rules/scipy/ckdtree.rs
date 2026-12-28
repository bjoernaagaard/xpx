use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/ckdtree",
    name: "ckdtree",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use KDTree instead of the backward-compatible name cKDTree.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let old_name = match &*call.func {
        Expr::Attribute(attr) => Some(attr.attr.range()),
        // An alias is often `KDTree` itself, in code that supports several SciPy versions.
        Expr::Name(name) if name.id.as_str() != "cKDTree" => return,
        // Only a file that already imports KDTree by name gets a fix.
        name => super::existing_replacement(checker, call, "scipy.spatial", "KDTree")
            .map(|_| name.range()),
    };
    let fix = (!super::in_compat_code(checker))
        .then_some(old_name)
        .flatten()
        .map(|range| Fix::unsafe_edit(Edit::range_replacement("KDTree".into(), range)));
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "cKDTree is functionally identical to KDTree and SciPy keeps the name only for backward \
         compatibility, as its docstring says. Write KDTree, unless the code must run on SciPy \
         older than 1.6.",
        fix,
    );
}
