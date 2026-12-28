use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    add_argument, has_balanced_brackets, has_comment, has_trailing_comma, is_pandas_function,
    lists_every_argument, value_range,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/to-datetime-then-localize",
    name: "to-datetime-then-localize",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass `utc=True` to `to_datetime` instead of a later `tz_localize(\"UTC\")`.",
};

/// Check `pd.to_datetime(df["raw"]).dt.tz_localize("UTC")`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let (Expr::Attribute(localize), [Expr::StringLiteral(zone)], []) = (
        call.func.as_ref(),
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return;
    };
    let member = match localize.value.as_ref() {
        Expr::Attribute(accessor) if accessor.attr.as_str() == "dt" => accessor,
        _ => localize,
    };
    let Expr::Call(parse) = member.value.as_ref() else {
        return;
    };
    if !matches!(zone.value.to_str(), "UTC" | "utc")
        || !is_pandas_function(checker, &parse.func, "to_datetime")
        || parse.arguments.is_empty()
        || parse.arguments.find_argument("utc", 4).is_some()
        || any_over_expr(&call.func, |expr| {
            sets_utc(expr)
                || matches!(expr, Expr::Call(nested) if has_trailing_comma(checker, &nested.arguments))
        })
        || has_trailing_comma(checker, &call.arguments)
        || has_comment(checker, call.range())
    {
        return;
    }
    let message = format!(
        "to_datetime takes utc=True, which also reads text that carries an offset, where \
         tz_localize raises. Write {}({}, utc=True).",
        checker.slice(parse.func.as_ref()),
        checker.slice(parse.arguments.inner_range())
    );
    let localized = TextRange::new(value_range(checker, member).end(), call.end());
    let fix = (lists_every_argument(&parse.arguments) && has_balanced_brackets(checker, localized))
        .then(|| add_argument(checker, parse, "utc=True", localized))
        .flatten();
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

fn sets_utc(expr: &Expr) -> bool {
    matches!(expr, Expr::Call(call) if call.arguments.find_keyword("utc").is_some())
}
