use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::is_const_true;
use ruff_python_ast::{ExprCall, Keyword};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/ignored-problem-keyword",
    name: "ignored-problem-keyword",
    pack: Pack::Pymoo,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace Problem keywords that pymoo stores and never reads.",
};

const ELEMENTWISE_EVALUATION: &str = "elementwise_evaluation is not read since pymoo 0.6.0, so _evaluate gets the whole population \
     where the code expects one solution. A method of x[0], x[1] and x[2] returned [0.66, 0.93, \
     1.26] for three solutions whose values are [0.14, 0.77, 1.94]. Inherit from \
     ElementwiseProblem and drop the keyword.";
const PARALLELIZATION: &str = "parallelization is not read since pymoo 0.5.0, so the solutions are evaluated one after the \
     other. A starmap given this way was called 0 times in 3 generations. Pass \
     elementwise_runner=StarmapParallelization(pool.starmap), with StarmapParallelization from";
const TYPE_VAR: &str = "type_var is not a parameter of Problem since pymoo 0.5.0, which only stores it in \
     problem.data. A problem built with type_var=int had vtype None. Write vtype, the name of the \
     argument since pymoo 0.6.0.";

/// Check a call that sets up a problem.
pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    for keyword in &call.arguments.keywords {
        let Some(name) = &keyword.arg else {
            continue;
        };
        let (severity, message, fix) = match name.as_str() {
            "elementwise_evaluation" if is_const_true(&keyword.value) => (
                Severity::Error,
                ELEMENTWISE_EVALUATION,
                remove(checker, call, keyword),
            ),
            "parallelization" => {
                checker.report(
                    &RULE,
                    keyword.range(),
                    format!(
                        "{PARALLELIZATION} pymoo.parallelization, or from pymoo.core.problem before pymoo 0.6.1.6."
                    ),
                );
                continue;
            }
            "type_var" => {
                let fix = if call.arguments.find_keyword("vtype").is_some() {
                    remove(checker, call, keyword)
                } else {
                    Some(Fix::unsafe_edit(Edit::range_replacement(
                        "vtype".to_owned(),
                        name.range(),
                    )))
                };
                (Severity::Warning, TYPE_VAR, fix)
            }
            _ => continue,
        };
        checker.report_full(&RULE, severity, keyword.range(), message, fix);
    }
}

fn remove(checker: &Checker<'_>, call: &ExprCall, keyword: &Keyword) -> Option<Fix> {
    remove_keyword_argument(&call.arguments, keyword, checker.tokens(), checker.source())
        .map(Fix::unsafe_edit)
}
