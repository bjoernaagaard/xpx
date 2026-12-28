use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::is_imported_from;
use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/moead-arguments",
    name: "moead-arguments",
    pack: Pack::Pymoo,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Drop pop_size from MOEAD, and pass its decomposition as an object.",
};

const POP_SIZE: &str = "MOEAD sets pop_size to the number of reference directions since pymoo 0.5.0, and passing it \
     raises TypeError, \"got multiple values for keyword argument 'pop_size'\". Drop pop_size, and \
     change the number of directions to change the population.";

/// Check a call that builds `MOEAD` or `ParallelMOEAD`.
pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if let Some(keyword) = call.arguments.find_keyword("pop_size") {
        let fix =
            remove_keyword_argument(&call.arguments, keyword, checker.tokens(), checker.source())
                .map(Fix::unsafe_edit);
        checker.report_full(&RULE, RULE.severity, keyword.range(), POP_SIZE, fix);
    }
    let Some(keyword) = call.arguments.find_keyword("decomposition") else {
        return;
    };
    let value = &keyword.value;
    let known = match value {
        Expr::StringLiteral(text) => decomposition_class(text.value.to_str()),
        Expr::FString(_) => None,
        _ => return,
    };
    let advice = if known.is_some() {
        "Write the object that 0.4 built from the text, with PBI from pymoo.decomposition.pbi, \
         Tchebicheff from pymoo.decomposition.tchebicheff, WeightedSum from \
         pymoo.decomposition.weighted_sum, ASF from pymoo.decomposition.asf or \
         PerpendicularDistance from pymoo.decomposition.perp_dist, as in decomposition=PBI()."
    } else {
        "Pass an object, such as PBI() from pymoo.decomposition.pbi or Tchebicheff() from \
         pymoo.decomposition.tchebicheff."
    };
    let message = format!(
        "MOEAD takes the decomposition as an object since pymoo 0.5.0, and {} raises \
         AttributeError in the first generation, \"'str' object has no attribute 'do'\". {advice}",
        checker.slice(value)
    );
    let fix = known
        .filter(|(class, module)| {
            is_imported_from(checker, class, |home| {
                home == ["pymoo", "decomposition", *module]
            })
        })
        .map(|(class, _)| {
            Fix::unsafe_edit(Edit::range_replacement(format!("{class}()"), value.range()))
        });
    checker.report_full(&RULE, RULE.severity, keyword.range(), message, fix);
}

/// The class that pymoo 0.4 built from a text, and its module in `pymoo.decomposition`.
fn decomposition_class(text: &str) -> Option<(&'static str, &'static str)> {
    match text {
        "pbi" => Some(("PBI", "pbi")),
        "tchebi" => Some(("Tchebicheff", "tchebicheff")),
        "weighted-sum" => Some(("WeightedSum", "weighted_sum")),
        "asf" => Some(("ASF", "asf")),
        "perp_dist" => Some(("PerpendicularDistance", "perp_dist")),
        _ => None,
    }
}
