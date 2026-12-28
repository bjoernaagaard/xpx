use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/legacy-api",
    name: "legacy-api",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Safe,
    summary: "Replace legacy ndimage.sum and stats.ranksums calls.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, module: &str, member: &str) {
    match (module, member) {
        ("ndimage", "sum") => {
            let Expr::Attribute(attr) = &*call.func else {
                return;
            };
            let edit = Edit::range_replacement("sum_labels".into(), attr.attr.range());
            checker.report_with_fix(
                &RULE,
                attr.range(),
                "SciPy keeps ndimage.sum for backwards compatibility. Use ndimage.sum_labels.",
                Fix::safe_edit(edit),
            );
        }
        ("stats", "ranksums") => checker.report(
            &RULE,
            call.range(),
            "Use mannwhitneyu(x, y, use_continuity=False, method='asymptotic') in \
                 place of stats.ranksums. It reports the U statistic in place of a z \
                 score.",
        ),
        _ => {}
    }
}
