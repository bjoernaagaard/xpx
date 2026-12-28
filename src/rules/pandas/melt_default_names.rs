use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{is_pandas_function, lists_every_argument};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/melt-default-names",
    name: "melt-default-names",
    pack: Pack::Pandas,
    severity: Severity::Info,
    fix_safety: FixSafety::None,
    summary: "Name the column of old column names that `melt` makes with `var_name`.",
};

/// Check `df.melt(...)` and `pd.melt(df, ...)`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) || !lists_every_argument(&call.arguments) {
        return;
    }
    let position = if is_pandas_function(checker, &call.func, "melt") {
        3
    } else {
        2
    };
    if call
        .arguments
        .find_argument_value("var_name", position)
        .is_some()
    {
        return;
    }
    checker.report(
        &RULE,
        call.range(),
        "melt without var_name calls the column of old column names \"variable\", which does not \
         say what they are. Name it, as in var_name=\"year\", and name the values with value_name=.",
    );
}
