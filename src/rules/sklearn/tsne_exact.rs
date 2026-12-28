use super::{member, remove, string};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/tsne-exact",
    name: "tsne-exact",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use Barnes-Hut approximation instead of exact pairwise t-SNE forces.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if let Some(kw) = call.arguments.find_keyword("method")
        && string(kw) == Some("exact")
        && member(checker, &call.func, "manifold") == Some("TSNE")
    {
        let fix = remove(checker, call, kw).map(Fix::unsafe_edit);
        checker.report_full(&RULE,RULE.severity,call.range(),"Exact t-SNE computes forces for every pair of rows. Drop method=\"exact\" to use the faster Barnes-Hut approximation.",fix);
    }
}
