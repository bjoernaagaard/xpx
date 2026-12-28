use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use super::positive_decimal;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/group-time-series-split-folds",
    name: "group-time-series-split-folds",
    pack: Pack::Sklego,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "`GroupTimeSeriesSplit` tries every combination of split points above five folds too.",
};

const MESSAGE: &str = "GroupTimeSeriesSplit tries every combination of split points, so each extra fold multiplies the time. With 60 groups split took 1.08 s at n_splits=5 and 10.48 s at n_splits=6. Use 5 folds or fewer, or merge the groups into coarser periods first.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(folds) = call.arguments.find_argument_value("n_splits", 0) else {
        return;
    };
    if positive_decimal(checker, folds)
        && (checker.slice(folds).len() > 1 || checker.slice(folds) > "5")
    {
        let edit = Edit::range_replacement("5".into(), folds.range());
        checker.report_with_fix(&RULE, folds.range(), MESSAGE, Fix::unsafe_edit(edit));
    }
}
