use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/log-of-scipy-det",
    name: "log-of-scipy-det",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use numpy.linalg.slogdet to avoid determinant overflow and underflow.",
};

pub fn check(checker: &mut Checker<'_>, log: &ExprCall, inner: &ExprCall, numpy: &Expr) {
    if super::has_comment(checker, log) {
        return;
    }
    let det = if checker.semantic().match_builtin_expr(&inner.func, "abs")
        || matches!(&*inner.func, Expr::Attribute(attr) if super::same(&attr.value, numpy) && attr.attr.as_str() == "abs")
    {
        let [Expr::Call(det)] = &*inner.arguments.args else {
            return;
        };
        if !inner.arguments.keywords.is_empty() {
            return;
        }
        det
    } else {
        inner
    };
    let [matrix] = &*det.arguments.args else {
        return;
    };
    if !det.arguments.keywords.is_empty()
        || !super::rewriteable_call(checker, det)
        || !checker
            .semantic()
            .matches_qualified_name(&det.func, &["scipy", "linalg", "det"])
        || !checker.resolves_unambiguously_to_module(&det.func, "scipy")
    {
        return;
    }
    let replacement = format!(
        "{}.linalg.slogdet({})[1]",
        checker.slice(numpy),
        super::argument_text(checker, det, matrix)
    );
    checker.report_with_fix(&RULE, log.range(),
        "The determinant can overflow or underflow before taking its log. Use numpy.linalg.slogdet(a)[1] for the log absolute determinant.",
        Fix::unsafe_edit(Edit::range_replacement(replacement, log.range())));
}
