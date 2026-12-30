use ruff_python_ast::Expr;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, ValueCallback, ValueLambda, is_column, qualified_in, receiver_source, report_rewrite,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/apply-known-function",
    name: "apply-known-function",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace `len`, `round`, `pd.isna` or `pd.to_datetime` per value with the column form.",
};

pub(super) fn check<'a>(checker: &mut Checker<'a>, site: &ValueCallback<'a>) {
    if !checker.is_rule_enabled(&RULE) || !is_column(site.receiver) {
        return;
    }
    let column = receiver_source(checker, site.call);
    let finding = match site.lambda {
        Some(lambda) => rounded(checker, lambda, column),
        None => column_form(checker, site.callback, column),
    };
    if let Some((message, text)) = finding {
        report_rewrite(checker, &RULE, site.call, message, text.map(Rewrite::from));
    }
}

fn column_form<'a>(
    checker: &Checker<'a>,
    function: &'a Expr,
    column: &str,
) -> Option<(String, Option<String>)> {
    if checker.semantic().match_builtin_expr(function, "len") {
        let text = format!("{column}.str.len()");
        return Some((format!("Use {text} in place of len per value."), Some(text)));
    }
    let name = qualified_in(checker, function, "pandas")?;
    match name.segments() {
        ["pandas", "to_datetime"] => {
            let text = format!("{}({column})", checker.slice(function));
            Some((
                format!(
                    "pd.to_datetime takes the whole column, and calling it per value is much \
                     slower. Write {text}."
                ),
                Some(text),
            ))
        }
        ["pandas", method @ ("isna" | "isnull" | "notna" | "notnull")] => {
            let text = format!("{column}.{method}()");
            Some((
                format!("Use the column method {text} in place of a call per value."),
                Some(text),
            ))
        }
        _ => None,
    }
}

/// `lambda v: round(v, 2)`. `round(v)` returns an `int`, so it is not `column.round()`.
fn rounded<'a>(
    checker: &Checker<'a>,
    lambda: ValueLambda<'a>,
    column: &str,
) -> Option<(String, Option<String>)> {
    let Expr::Call(call) = lambda.body else {
        return None;
    };
    let digits = match (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) {
        ([value, digits], []) if lambda.is_parameter(value) => digits,
        ([value], [keyword])
            if lambda.is_parameter(value) && keyword.arg.as_deref() == Some("ndigits") =>
        {
            &keyword.value
        }
        _ => return None,
    };
    if digits.is_starred_expr() || !checker.semantic().match_builtin_expr(&call.func, "round") {
        return None;
    }
    let text = format!("{column}.round({})", checker.slice(digits));
    let message = format!("Use {text} in place of round per value.");
    Some((
        message,
        (!lambda.mentions_parameter(digits)).then_some(text),
    ))
}
