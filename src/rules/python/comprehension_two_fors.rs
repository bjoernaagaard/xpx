use ruff_python_ast::{Expr, PythonVersion};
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

const MESSAGE: &str = "This comprehension has more than one for. Write a nested loop.";
const FLATTEN_MESSAGE: &str = "This comprehension has more than one for. Write a nested loop, or flatten with [*xs for xs in lists] on Python 3.15.";
const FLATTEN_MESSAGE_PY315: &str = "This comprehension has more than one for. Write a nested loop, or flatten with [*xs for xs in lists].";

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
        let message = if is_simple_list_flatten(expr) {
            if checker.target_version() >= PythonVersion::PY315 {
                FLATTEN_MESSAGE_PY315
            } else {
                FLATTEN_MESSAGE
            }
        } else {
            MESSAGE
        };
        checker.report_full(&RULE, RULE.severity, expr.range(), message, fix);
    }
}

fn is_simple_list_flatten(expr: &Expr) -> bool {
    let Expr::ListComp(comp) = expr else {
        return false;
    };
    let [outer, inner] = comp.generators.as_slice() else {
        return false;
    };
    !outer.is_async
        && !inner.is_async
        && outer.ifs.is_empty()
        && inner.ifs.is_empty()
        && matches!(
            (&outer.target, &inner.iter, &inner.target, comp.elt.as_ref()),
            (
                Expr::Name(o),
                Expr::Name(i_iter),
                Expr::Name(i_tgt),
                Expr::Name(elt)
            ) if o.id == i_iter.id && i_tgt.id == elt.id
        )
}
