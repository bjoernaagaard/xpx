use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{is_integer_literal, is_pandas_function, lists_every_argument};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/to-datetime-numeric-format",
    name: "to-datetime-numeric-format",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Avoid numeric input with a date format in `to_datetime`.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let arguments = &call.arguments;
    if !checker.is_rule_enabled(&RULE)
        || !is_pandas_function(checker, &call.func, "to_datetime")
        || !lists_every_argument(arguments)
        || arguments.find_keyword("unit").is_some()
        || arguments.find_keyword("origin").is_some_and(|keyword| {
            !matches!(&keyword.value, Expr::StringLiteral(origin) if origin.value.to_str() == "unix")
        })
        || !matches!(
            (arguments.args.len(), arguments.find_keyword("arg")),
            (1, None) | (0, Some(_))
        )
        || !arguments.find_keyword("format").is_some_and(|keyword| {
            matches!(&keyword.value, Expr::StringLiteral(format) if format.value.to_str().contains('%'))
        })
    {
        return;
    }
    let Some(value) = arguments.find_argument_value("arg", 0) else {
        return;
    };
    let numeric = match value {
        Expr::List(list) => !list.elts.is_empty() && list.elts.iter().all(is_integer_literal),
        Expr::Tuple(tuple) => !tuple.elts.is_empty() && tuple.elts.iter().all(is_integer_literal),
        _ => is_integer_literal(value),
    };
    if numeric {
        checker.report(
            &RULE,
            value.range(),
            "pandas 3.1 deprecates numbers with a date format. For calendar dates, pass strings; for epochs, specify unit instead of format.",
        );
    }
}
