use ruff_diagnostics::Fix;
use ruff_python_ast::{ArgOrKeyword, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/skfolio-cpcv-zero-purge",
    name: "skfolio-cpcv-zero-purge",
    pack: Pack::Skfolio,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Check for zero purge and embargo gaps in combinatorial validation.",
};

const MESSAGE: &str = "Both skfolio combinatorial validation gaps are zero. If observations or labels overlap across a fold boundary, size purged_size and embargo_size for that overlap.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    let purge = args.find_argument_value("purged_size", 2);
    let embargo = args.find_argument_value("embargo_size", 3);
    if args.iter_source_order().any(ArgOrKeyword::is_variadic)
        || [purge, embargo]
            .into_iter()
            .flatten()
            .any(|expr| super::number(expr) != Some(0.0))
    {
        return;
    }
    let edit = super::set_option(checker, call, purge, "purged_size", "1");
    checker.report_fact(
        &RULE,
        call.range(),
        MESSAGE,
        edit.map(Fix::unsafe_edit),
        Evidence::note(
            purge
                .or(embargo)
                .map_or_else(|| args.range(), Ranged::range),
            "Combinatorial cross-validation with both gaps zero or omitted",
        ),
    );
}
