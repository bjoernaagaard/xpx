use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::lists_every_argument;

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-search-sorted-list-target",
    name: "polars-search-sorted-list-target",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Avoid ambiguous bare list targets in Polars 2.x search_sorted.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, receiver: &'a Expr) {
    let arguments = &call.arguments;
    if !lists_every_argument(arguments)
        || (!arguments.args.is_empty() && arguments.find_keyword("element").is_some())
    {
        return;
    }
    let Some(value @ Expr::List(_)) = arguments.find_argument_value("element", 0) else {
        return;
    };
    let is_receiver = |expr: &Expr| {
        matches!(expr, Expr::Call(origin) if ["Series", "col"]
            .iter().any(|member| super::is_polars(checker, &origin.func, member)))
    };
    if is_receiver(receiver) || checker.all_assignments_match(receiver, is_receiver) {
        checker.report(
            &RULE,
            value.range(),
            "Polars 2.x rejects a bare list in search_sorted. Use a Polars Series for multiple keys or lit([...]) for one list-valued key.",
        );
    }
}
