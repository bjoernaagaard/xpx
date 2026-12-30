use ruff_python_ast::{Arguments, Expr, Number};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, ValueCallback, ValueLambda, column_expression, isolated_module_member,
    receiver_source, report_rewrite,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/apply-date-method",
    name: "apply-date-method",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Call a date method through `.dt` on the whole column instead of once per value.",
};

pub(super) fn check<'a>(checker: &mut Checker<'a>, site: &ValueCallback<'a>) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(lambda) = site.lambda else {
        return;
    };
    let dates = site.date_accessor(checker);
    let finding = if is_iso_week(lambda) {
        let text = format!("{dates}.isocalendar().week");
        Some((
            format!("This calls isocalendar once per value. Call {text}."),
            Some(Rewrite::from(text)),
        ))
    } else if let Some((method, arguments)) = lambda.method_call()
        && !lambda.is_used_in_arguments(arguments)
    {
        if arguments.is_empty() {
            without_arguments(checker, site, lambda, &dates, method)
        } else {
            with_arguments(checker, &dates, method, arguments)
        }
    } else {
        None
    };
    if let Some((message, rewrite)) = finding {
        report_rewrite(checker, &RULE, site.call, message, rewrite);
    }
}

type Finding = (String, Option<Rewrite>);

fn without_arguments<'a>(
    checker: &Checker<'a>,
    site: &ValueCallback<'a>,
    lambda: ValueLambda<'a>,
    dates: &str,
    method: &str,
) -> Option<Finding> {
    let column = receiver_source(checker, site.call);
    let finding = match method {
        "weekday" => {
            let text = format!("{dates}.weekday");
            (
                format!("This calls weekday once per value. Write {text} on the whole column."),
                Some(Rewrite::from(text)),
            )
        }
        "date" => {
            let text = format!("{dates}.date");
            (
                format!(
                    "This calls date once per value. Call {text}, or {dates}.normalize() to \
                     keep a datetime column."
                ),
                Some(Rewrite::from(text)),
            )
        }
        "timestamp" => (
            format!(
                "This calls timestamp once per value. Write ({column} - \
                 pd.Timestamp(\"1970-01-01\")) / pd.Timedelta(\"1s\") on the whole column."
            ),
            seconds_since_epoch(checker, site, lambda, column),
        ),
        "toordinal" => (
            format!(
                "This calls toordinal once per value. Subtract a start date from the whole column \
                 and divide by a Timedelta, as in ({column} - pd.Timestamp(\"1970-01-01\")) / \
                 pd.Timedelta(\"1D\")."
            ),
            None,
        ),
        _ if is_accessor_method(method) => accessor_method(dates, method, "()"),
        _ => return None,
    };
    Some(finding)
}

fn with_arguments(
    checker: &Checker<'_>,
    dates: &str,
    method: &str,
    arguments: &Arguments,
) -> Option<Finding> {
    let (called, text) = match (method, arguments.args.as_ref(), arguments.keywords.as_ref()) {
        ("replace", [], [keyword])
            if keyword.arg.as_deref() == Some("tzinfo") && keyword.value.is_none_literal_expr() =>
        {
            ("replace", format!("{dates}.tz_localize(None)"))
        }
        ("astimezone", [zone], []) if !zone.is_starred_expr() => (
            "astimezone",
            format!("{dates}.tz_convert({})", checker.slice(zone)),
        ),
        _ if is_accessor_method(method) => {
            return Some(accessor_method(dates, method, checker.slice(arguments)));
        }
        _ => return None,
    };
    Some((
        format!("This calls {called} once per value. Write {text} on the whole column."),
        Some(Rewrite::from(text)),
    ))
}

fn accessor_method(dates: &str, method: &str, arguments: &str) -> Finding {
    (
        format!(
            "This calls {method} once per value. Write {dates}.{method}(...) on the whole \
             column."
        ),
        Some(Rewrite::from(format!("{dates}.{method}{arguments}"))),
    )
}

/// Date methods that `.dt` has under the same name. `round` is absent, because `v.round(2)` is
/// more often a number.
fn is_accessor_method(method: &str) -> bool {
    matches!(
        method,
        "floor"
            | "ceil"
            | "normalize"
            | "tz_localize"
            | "tz_convert"
            | "day_name"
            | "month_name"
            | "to_period"
            | "total_seconds"
    )
}

/// `v.isocalendar()[1]` or `v.isocalendar().week`.
fn is_iso_week(lambda: ValueLambda<'_>) -> bool {
    let calendar = match lambda.body {
        Expr::Attribute(attr) if attr.attr.as_str() == "week" => &attr.value,
        Expr::Subscript(subscript)
            if matches!(
                subscript.slice.as_ref(),
                Expr::NumberLiteral(number)
                    if matches!(&number.value, Number::Int(int) if int.as_u8() == Some(1))
            ) =>
        {
            &subscript.value
        }
        _ => return false,
    };
    matches!(
        lambda.method_call_in(calendar),
        Some(("isocalendar", arguments)) if arguments.is_empty()
    )
}

fn seconds_since_epoch<'a>(
    checker: &Checker<'a>,
    site: &ValueCallback<'a>,
    lambda: ValueLambda<'a>,
    column: &str,
) -> Option<Rewrite> {
    let (timestamp, import) = isolated_module_member(checker, "pandas", "pd", "Timestamp")?;
    let (timedelta, timedelta_import) =
        isolated_module_member(checker, "pandas", "pd", "Timedelta")?;
    let text = format!("({column} - {timestamp}(\"1970-01-01\")) / {timedelta}(\"1s\")");
    Some(Rewrite {
        text: column_expression(checker, site.call, lambda.body, text),
        import: import.combine(timedelta_import),
    })
}
