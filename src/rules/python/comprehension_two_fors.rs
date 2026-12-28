use ruff_python_ast::Expr;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/comprehension-two-fors",
    name: "comprehension-two-fors",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use explicit loops for comprehensions with multiple for clauses.",
};

const MESSAGE: &str = "This comprehension has more than one for. Write a nested loop, or flatten with [*xs for xs in lists] on Python 3.15.";

pub fn check(checker: &mut Checker<'_>, expr: &Expr) {
    let count = match expr {
        Expr::ListComp(c) => c.generators.len(),
        Expr::SetComp(c) => c.generators.len(),
        Expr::DictComp(c) => c.generators.len(),
        Expr::Generator(c) => c.generators.len(),
        _ => return,
    };
    if count > 1 {
        let fix = super::collection_loop(checker, expr);
        checker.report_full(&RULE, RULE.severity, expr.range(), MESSAGE, fix);
    }
}
