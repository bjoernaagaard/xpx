use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::{is_named_problem_init, name_argument};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/positional-problem-bounds",
    name: "positional-problem-bounds",
    pack: Pack::Pymoo,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass the bounds of a problem as xl and xu, not by position.",
};

/// Check a call that sets up a problem.
pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let arguments = &call.arguments;
    // `Problem.__init__(self, ...)` passes the object first.
    let counts = if is_named_problem_init(checker, call) {
        4
    } else {
        3
    };
    let Some(bounds) = arguments.args.get(counts..) else {
        return;
    };
    let (lower, upper) = match (bounds, arguments.find_keyword("xu")) {
        ([lower, upper], None) => (lower, Some(upper)),
        ([lower], Some(_)) => (lower, None),
        _ => return,
    };
    if arguments.args.iter().any(Expr::is_starred_expr)
        || arguments.find_keyword("xl").is_some()
        || matches!(lower, Expr::NumberLiteral(number) if number.value.is_int())
    {
        return;
    }
    let message = format!(
        "The fourth positional argument of Problem is n_eq_constr since pymoo 0.6.0, where 0.5 had \
         xl there, so {} is read as the number of equality constraints and not as the lower \
         bounds. On pymoo 0.6.2, Problem(2, 1, 0, np.zeros(2), np.ones(2)) built a problem with xl \
         [1, 1] and xu None with no error, and minimize then raised TypeError, \"only integer \
         scalar arrays can be converted to a scalar index\". Pass xl= and xu= by keyword, as in \
         Problem(2, 1, 0, xl=np.zeros(2), xu=np.ones(2)).",
        checker.slice(lower)
    );
    let fix = name_argument(checker, arguments, lower, "xl").and_then(|edit| {
        let rest = match upper {
            Some(upper) => Some(name_argument(checker, arguments, upper, "xu")?),
            None => None,
        };
        Some(Fix::unsafe_edits(edit, rest))
    });
    checker.report_full(&RULE, RULE.severity, arguments.range(), message, fix);
}
