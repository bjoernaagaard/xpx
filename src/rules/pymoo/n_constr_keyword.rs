use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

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
    // In pymoo 0.6.x `Problem(n_constr=...)` stores `"n_constr"` in `self.data`, whereas
    // `Problem(n_ieq_constr=...)` leaves `self.data` empty, so keep this rename conservatively
    // `Unsafe` even when `pymoo >= 0.6.0` is declared.
    checker.report_with_fix(&RULE, name.range(), MESSAGE, Fix::unsafe_edit(edit));
}
