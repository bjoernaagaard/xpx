use ruff_python_ast::Expr;
use ruff_source_file::LineRanges;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/comprehension-multi-line",
    name: "comprehension-multi-line",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Expand multi-line comprehensions into loops.",
};

const MESSAGE: &str = "This comprehension runs over more than one line. Write a loop, or give the expression for one item a name and a function.";

pub fn check(checker: &mut Checker<'_>, expr: &Expr) {
    if checker.source().contains_line_break(expr.range()) {
        let fix = super::collection_loop(checker, expr);
        checker.report_full(&RULE, RULE.severity, expr.range(), MESSAGE, fix);
    }
}
