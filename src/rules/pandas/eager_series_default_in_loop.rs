use ruff_python_ast::{Expr, ExprCall, Number};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{is_pandas_function, lists_every_argument};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/eager-series-default-in-loop",
    name: "eager-series-default-in-loop",
    pack: Pack::Pandas,
    severity: Severity::Info,
    fix_safety: FixSafety::None,
    summary: "Avoid building a fallback Series before every lookup in a loop.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) || !checker.in_loop() {
        return;
    }
    let Expr::Attribute(method) = call.func.as_ref() else {
        return;
    };
    let args = &call.arguments;
    if !matches!(method.value.as_ref(), Expr::Name(_))
        || !lists_every_argument(args)
        || !matches!((args.args.len(), args.keywords.len()), (2, 0) | (1, 1))
    {
        return;
    }
    let Some(Expr::Call(series)) = args.find_argument_value("default", 1) else {
        return;
    };
    let arguments = &series.arguments;
    if !is_pandas_function(checker, &series.func, "Series")
        || !lists_every_argument(arguments)
        || arguments.args.len() != 1
        || arguments.keywords.len() != 1
        || !matches!(&arguments.args[0], Expr::NumberLiteral(number) if matches!(number.value, Number::Int(_) | Number::Float(_)))
        || !matches!(arguments.find_keyword("index").map(|keyword| &keyword.value), Some(Expr::Attribute(index)) if index.attr.as_str() == "index" && matches!(index.value.as_ref(), Expr::Name(_)))
    {
        return;
    }
    checker.report(
        &RULE,
        series.range(),
        "This Series is built before every lookup. If get returns its default only on misses and hits are common, build the Series on a miss instead.",
    );
}
