use ruff_python_ast::{ArgOrKeyword, Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/skfolio-cost-periodicity",
    name: "skfolio-cost-periodicity",
    pack: Pack::Skfolio,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Check fee periodicity and omitted previous portfolio holdings.",
};

const FEES: &str = "skfolio applies management fees on each return observation. Confirm that management_fees uses the same period as the data.";
const COSTS: &str = "Set previous_weights if your skfolio portfolio already holds assets. A 1% transaction cost charged 0.01 with omitted holdings and 0 with identical holdings.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let args = &call.arguments;
    if let Some(fees) = args.find_keyword("management_fees")
        && matches!(
            fees.value,
            Expr::NumberLiteral(_) | Expr::List(_) | Expr::Tuple(_) | Expr::Dict(_)
        )
        && super::number(&fees.value) != Some(0.0)
    {
        checker.report_fact(
            &RULE,
            call.range(),
            FEES,
            None,
            Evidence::note(fees.range(), "Explicit management fee argument"),
        );
    }
    if let Some(costs) = args.find_keyword("transaction_costs")
        && !costs.value.is_none_literal_expr()
        && super::number(&costs.value) != Some(0.0)
        && args.find_keyword("previous_weights").is_none()
        && !(name == "Portfolio" && args.find_positional(2).is_some())
        && !args.iter_source_order().any(ArgOrKeyword::is_variadic)
    {
        checker.report_fact(
            &RULE,
            call.range(),
            COSTS,
            None,
            Evidence::note(
                costs.range(),
                "Transaction costs supplied without previous weights",
            ),
        );
    }
}
