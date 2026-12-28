use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprAttribute;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::pymc::is_pymc_root_module;

pub static RULE: RuleMeta = RuleMeta {
    id: "pymc/deprecated-root-namespace",
    name: "deprecated-root-namespace",
    pack: Pack::Pymc,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Use canonical PyMC submodules instead of deprecated root namespace aliases.",
};

pub fn check<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
    if !checker.is_rule_enabled(&RULE) || !attr.ctx.is_load() {
        return;
    }

    let name = attr.attr.as_str();
    let Some((submodule, min_pymc)) = relocated_submodule(name) else {
        return;
    };

    if !is_pymc_root_module(checker, &attr.value) {
        return;
    }

    let obj = checker.slice(attr.value.as_ref());
    let message = format!(
        "{obj}.{name} moved out of the pymc root namespace in PyMC 6 and will be removed in 2027. Use {obj}.{submodule}.{name} instead."
    );
    let edit = Edit::range_replacement(format!("{submodule}.{name}"), attr.attr.range());
    let fix = match min_pymc {
        None => Fix::safe_edit(edit),
        Some(floor) => checker.version_gated_edit("pymc", floor, edit),
    };
    checker.report_with_fix(&RULE, attr.range(), message, fix);
}

fn relocated_submodule(name: &str) -> Option<(&'static str, Option<&'static [u64]>)> {
    match name {
        "invlogit"
        | "logit"
        | "probit"
        | "invprobit"
        | "logsumexp"
        | "logaddexp"
        | "expand_packed_triangular" => Some(("math", None)),
        "compute_log_prior" => Some(("stats", Some(&[6, 0]))),
        "SamplingError"
        | "ShapeError"
        | "ShapeWarning"
        | "ImputationWarning"
        | "TruncationError"
        | "DtypeError"
        | "BlockModelAccessError"
        | "IncorrectArgumentsError"
        | "NotConstantValueError"
        | "TraceDirectoryError"
        | "UndefinedMomentException" => Some(("exceptions", None)),
        "convert_data" => Some(("pytensorf", Some(&[5, 15, 1]))),
        "gradient"
        | "hessian"
        | "hessian_diag"
        | "jacobian"
        | "floatX"
        | "intX"
        | "cont_inputs"
        | "inputvars"
        | "convert_observed_data" => Some(("pytensorf", Some(&[5, 0]))),
        _ => None,
    }
}
