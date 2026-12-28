use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use super::{has_unpacked_keywords, is_unambiguous_problem_init};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/n-constr-keyword",
    name: "n-constr-keyword",
    pack: Pack::Pymoo,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass the number of constraints as n_ieq_constr or n_eq_constr.",
};

const MESSAGE: &str = "n_constr is no longer a parameter of Problem since pymoo 0.6.0, which reads \
                       it from **kwargs as n_ieq_constr. Write n_ieq_constr for the constraints in \
                       out[\"G\"], and n_eq_constr for those in out[\"H\"].";

/// Check a call that sets up a problem.
pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(keyword) = call.arguments.find_keyword("n_constr") else {
        return;
    };
    let Some(name) = &keyword.arg else {
        return;
    };
    if call.arguments.find_keyword("n_ieq_constr").is_some() {
        return;
    }
    let edit = Edit::range_replacement("n_ieq_constr".to_owned(), name.range());
    // `n_ieq_constr` sits at positional index 2 on `Problem(...)` (index 3 with `self`), so guard
    // against positional, `**kwargs`, or multiple-inheritance `super()` dispatch ambiguity.
    let collision_risk = has_unpacked_keywords(&call.arguments)
        || !is_unambiguous_problem_init(checker, call)
        || call.arguments.args.len() > 2
        || call
            .arguments
            .args
            .iter()
            .any(ruff_python_ast::Expr::is_starred_expr);
    let fix = if collision_risk {
        Fix::unsafe_edit(edit)
    } else {
        checker.version_gated_edit("pymoo", &[0, 6, 0], edit)
    };
    checker.report_with_fix(&RULE, name.range(), MESSAGE, fix);
}
