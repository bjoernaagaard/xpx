use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/exact-symmetry-check",
    name: "exact-symmetry-check",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Check exact matrix symmetry with scipy.linalg.issymmetric.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let [matrix, Expr::Attribute(transpose)] = &*call.arguments.args else {
        return;
    };
    if transpose.attr.as_str() != "T"
        || !call.arguments.keywords.is_empty()
        || !super::same(matrix, &transpose.value)
        || !super::module_member(checker, &call.func, "numpy", "array_equal")
    {
        return;
    }
    let fix = super::replace_with_member(
        checker,
        call,
        "scipy.linalg",
        "issymmetric",
        format!(
            "issymmetric({})",
            super::argument_text(checker, call, matrix)
        ),
    );
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "Comparing a matrix with its transpose checks every entry. \
                 scipy.linalg.issymmetric checks in place and stops at the first \
                 mismatch.",
        fix,
    );
}
