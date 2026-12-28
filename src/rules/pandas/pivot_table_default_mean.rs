use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{append_argument, lists_every_argument};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/pivot-table-default-mean",
    name: "pivot-table-default-mean",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Name the aggregation of `pivot_table`, which takes the mean without saying so.",
};

/// Check `df.pivot_table(index="k", columns="a", values="b")`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let arguments = &call.arguments;
    // The fourth position is `aggfunc` in the method. The spec skips it in `pd.pivot_table` too,
    // where it is `columns`.
    if !checker.is_rule_enabled(&RULE)
        || !matches!(
            call.func.as_ref(),
            Expr::Attribute(attr) if attr.attr.as_str() == "pivot_table"
        )
        || arguments.find_keyword("aggfunc").is_some()
        || arguments.args.len() >= 4
        || !lists_every_argument(arguments)
    {
        return;
    }
    let fix = append_argument(checker, arguments, "aggfunc=\"mean\"");
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "pivot_table without aggfunc takes the mean of the rows that share a cell and says \
         nothing. Two rows of 10 and 30 came back as 20.0. Name the aggregation, as in \
         aggfunc=\"sum\" or aggfunc=\"mean\", or call pivot, which raises ValueError when a cell \
         has more than one row.",
        fix,
    );
}
