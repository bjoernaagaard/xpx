use ruff_python_ast::{Arguments, Expr, Number, Operator};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, ValueCallback, ValueLambda, can_write_receiver, column_expression,
    isolated_module_member, qualified_in, receiver_source, report_rewrite,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/apply-on-dates",
    name: "apply-on-dates",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Do date arithmetic and formatting on the whole column instead of once per date.",
};

pub(super) fn check<'a>(checker: &mut Checker<'a>, site: &ValueCallback<'a>) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(lambda) = site.lambda else {
        return;
    };
    let finding = if let Some((method, arguments)) = lambda.method_call() {
        match method {
            "replace" if is_first_day(arguments) => Some(first_of_month(checker, site, lambda)),
            "strftime" => formatted(checker, site, lambda, arguments),
            _ => None,
        }
    } else {
        shifted(checker, site, lambda)
    };
    if let Some((message, rewrite)) = finding {
        report_rewrite(checker, &RULE, site.call, message, rewrite);
    }
}

type Finding = (String, Option<Rewrite>);

/// `v + pd.Timedelta(days=7)` or `v - timedelta(days=7)`.
fn shifted<'a>(
    checker: &Checker<'a>,
    site: &ValueCallback<'a>,
    lambda: ValueLambda<'a>,
) -> Option<Finding> {
    let Expr::BinOp(binary) = lambda.body else {
        return None;
    };
    if !matches!(binary.op, Operator::Add | Operator::Sub)
        || !lambda.is_parameter(&binary.left)
        || lambda.mentions_parameter(&binary.right)
        || !starts_with_offset(checker, &binary.right)
    {
        return None;
    }
    let (text, _) = lambda.body_on_column(checker, receiver_source(checker, site.call));
    let text = column_expression(checker, site.call, lambda.body, text);
    Some((
        format!("Date arithmetic per value runs in Python. Write {text} on the whole column."),
        Some(Rewrite::from(text)),
    ))
}

/// Returns `true` for `pd.Timedelta(...)`, `pd.DateOffset(...)`, `pd.offsets.X(...)` or
/// `timedelta(...)`, also as the first operand of further arithmetic such as `timedelta(1) * 3`.
fn starts_with_offset<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    match expr {
        Expr::BinOp(binary) => starts_with_offset(checker, &binary.left),
        Expr::Call(call) => {
            qualified_in(checker, &call.func, "pandas").is_some_and(|name| {
                matches!(
                    name.segments(),
                    ["pandas", "Timedelta" | "DateOffset"]
                        | ["pandas", "offsets", _]
                        | ["pandas", "tseries", "offsets", _]
                )
            }) || qualified_in(checker, &call.func, "datetime")
                .is_some_and(|name| name.segments() == ["datetime", "timedelta"])
        }
        _ => false,
    }
}

/// Returns `true` for the arguments of `v.replace(day=1)`.
fn is_first_day(arguments: &Arguments) -> bool {
    let ([], [keyword]) = (arguments.args.as_ref(), arguments.keywords.as_ref()) else {
        return false;
    };
    keyword.arg.as_deref() == Some("day")
        && matches!(
            &keyword.value,
            Expr::NumberLiteral(number)
                if matches!(&number.value, Number::Int(int) if int.as_u8() == Some(1))
        )
}

fn first_of_month<'a>(
    checker: &Checker<'a>,
    site: &ValueCallback<'a>,
    lambda: ValueLambda<'a>,
) -> Finding {
    let column = receiver_source(checker, site.call);
    let dates = site.date_accessor(checker);
    let write =
        |to_timedelta: &str| format!("{column} - {to_timedelta}({dates}.day - 1, unit=\"D\")");
    let rewrite = isolated_module_member(checker, "pandas", "pd", "to_timedelta")
        .filter(|_| can_write_receiver(site.receiver, 2))
        .map(|(to_timedelta, import)| Rewrite {
            text: column_expression(checker, site.call, lambda.body, write(&to_timedelta)),
            import,
        });
    (
        format!(
            "replace per value runs in Python. Write {} for the same day and time in the first of \
             the month.",
            write("pd.to_timedelta")
        ),
        rewrite,
    )
}

fn formatted<'a>(
    checker: &Checker<'a>,
    site: &ValueCallback<'a>,
    lambda: ValueLambda<'a>,
    arguments: &'a Arguments,
) -> Option<Finding> {
    let format = match (arguments.args.as_ref(), arguments.keywords.as_ref()) {
        ([format], []) => format,
        ([], [keyword]) if keyword.arg.as_deref() == Some("format") => &keyword.value,
        _ => return None,
    };
    let text = format!(
        "{}.strftime({})",
        site.date_accessor(checker),
        checker.slice(format)
    );
    let message = format!("strftime per value runs in Python. Write {text}.");
    let has_one_format = !format.is_starred_expr() && !lambda.mentions_parameter(format);
    Some((message, has_one_format.then(|| Rewrite::from(text))))
}
