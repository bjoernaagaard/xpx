use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/skfolio-base-hierarchical-check",
    name: "skfolio-base-hierarchical-check",
    pack: Pack::Skfolio,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Detect legacy BaseHierarchicalOptimization checks and class bases.",
};

#[cfg(feature = "typed")]
use super::typed::{diagnostic, evidence, guarded, import_fix, origin, skfolio};
#[cfg(feature = "typed")]
use crate::checker::Checker;
#[cfg(feature = "typed")]
use ruff_diagnostics::Edit;
#[cfg(feature = "typed")]
use ruff_python_ast::{ExprCall, StmtClassDef};
#[cfg(feature = "typed")]
use ruff_text_size::Ranged;

#[cfg(feature = "typed")]
pub fn hierarchical(name: &str) -> bool {
    matches!(
        name,
        "HierarchicalRiskParity"
            | "HierarchicalEqualRiskContribution"
            | "SchurComplementary"
            | "NestedClustersOptimization"
    )
}

#[cfg(feature = "typed")]
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let [subject, base] = call.arguments.args.as_ref() else {
        return;
    };
    if skfolio(checker, base) != Some("BaseHierarchicalOptimization") || guarded(checker, call) {
        return;
    }
    let func = origin(checker, subject).map_or(subject, |c| &c.func);
    if !skfolio(checker, func).is_some_and(hierarchical) {
        return;
    }
    let mut report = diagnostic(
        checker,
        &RULE,
        call.range(),
        "skfolio HRP, HERC and Schur all return False in checks against BaseHierarchicalOptimization. Use BaseOptimization for any optimizer or check specific classes.",
        base,
    );
    report.evidence.push(evidence(checker, func));
    checker.emit(report);
}

#[cfg(feature = "typed")]
pub fn check_class(checker: &mut Checker<'_>, class: &StmtClassDef) {
    for base in class.bases() {
        if skfolio(checker, base) != Some("BaseHierarchicalOptimization") {
            continue;
        }
        let mut report = diagnostic(
            checker,
            &RULE,
            base.range(),
            "BaseHierarchicalOptimization is deprecated in skfolio. Inherit from BaseOptimization and implement fit to set weights_.",
            base,
        );
        report.fix = import_fix(
            checker,
            "skfolio.optimization",
            "BaseOptimization",
            Edit::range_replacement("BaseOptimization".into(), base.range()),
        );
        checker.emit(report);
    }
}
