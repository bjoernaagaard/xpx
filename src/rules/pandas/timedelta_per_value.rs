use ruff_python_ast::name::QualifiedName;
use ruff_python_ast::{Expr, ExprCall, Operator};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, ValueCallback, ValueLambda, is_pandas_function, isolated_module_member, method_call,
    qualified_in, receiver_source, report_rewrite, value_range,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/timedelta-per-value",
    name: "timedelta-per-value",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Convert a whole column with `to_timedelta` instead of one value at a time.",
};

/// Check `df["days"].apply(lambda days: pd.Timedelta(days=days))`.
pub(super) fn check<'a>(checker: &mut Checker<'a>, site: &ValueCallback<'a>) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some((built, unit)) = site.lambda.and_then(|lambda| duration(checker, lambda)) else {
        return;
    };
    let arguments = format!("({}, unit={unit})", receiver_source(checker, site.call));
    let message = format!(
        "This builds one {built} per value. Write pd.to_timedelta{arguments} on the whole column."
    );
    let rewrite = isolated_module_member(checker, "pandas", "pd", "to_timedelta").map(
        |(function, import)| Rewrite {
            text: format!("{function}{arguments}"),
            import,
        },
    );
    report_rewrite(checker, &RULE, site.call, message, rewrite);
}

/// The class and the source of the unit in `lambda v: pd.Timedelta(days=v)` and in
/// `lambda v: pd.Timedelta(v, unit="D")`.
fn duration<'a>(checker: &Checker<'a>, lambda: ValueLambda<'a>) -> Option<(&'a str, String)> {
    let call = lambda.body.as_call_expr()?;
    let is_timedelta = is_pandas_function(checker, &call.func, "Timedelta");
    let arguments = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    );
    if let ([], [count]) = arguments {
        let is_duration = is_timedelta
            || is_pandas_function(checker, &call.func, "DateOffset")
            || qualified_in(checker, &call.func, "datetime")
                .as_ref()
                .map(QualifiedName::segments)
                == Some(&["datetime", "timedelta"]);
        let unit = match count.arg.as_deref()? {
            "weeks" => "W",
            "days" => "D",
            "hours" => "h",
            "minutes" => "min",
            "seconds" => "s",
            "milliseconds" => "ms",
            "microseconds" => "us",
            _ => return None,
        };
        return (is_duration && lambda.is_parameter(&count.value))
            .then(|| (checker.slice(call.func.as_ref()), format!("\"{unit}\"")));
    }
    let (count, unit) = match arguments {
        ([count, unit], []) => (count, unit),
        ([count], [unit]) if unit.arg.as_deref() == Some("unit") => (count, &unit.value),
        _ => return None,
    };
    (is_timedelta && lambda.is_parameter(count) && unit.is_string_literal_expr())
        .then(|| ("Timedelta", checker.slice(unit).to_string()))
}

/// Check `pd.to_timedelta(df["days"].astype(str) + " days")`.
pub fn check_text<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) || !is_pandas_function(checker, &call.func, "to_timedelta") {
        return;
    }
    let ([Expr::BinOp(sum)], []) = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return;
    };
    let (Operator::Add, Some(numbers), text @ (Expr::StringLiteral(_) | Expr::FString(_))) =
        (sum.op, numbers_as_text(checker, &sum.left), &*sum.right)
    else {
        return;
    };
    let start = "This writes each number as text and parses it again.";
    let Some(unit) = unit_in_text(text) else {
        checker.report(
            &RULE,
            call.range(),
            format!(
                "{start} Pass the numbers to pd.to_timedelta with a unit, such as \
                 pd.to_timedelta(df[\"n\"], unit=\"D\")."
            ),
        );
        return;
    };
    let code = format!(
        "{}({numbers}, unit=\"{unit}\")",
        checker.slice(call.func.as_ref())
    );
    let message = format!("{start} Write {code}.");
    report_rewrite(checker, &RULE, call, message, Some(Rewrite::from(code)));
}

/// Source of `numbers` in `numbers.astype(str)`.
fn numbers_as_text<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a str> {
    let (astype, arguments) = method_call(expr)?;
    let ([dtype], []) = (arguments.args.as_ref(), arguments.keywords.as_ref()) else {
        return None;
    };
    let is_text = match dtype {
        Expr::StringLiteral(name) => name.value.to_str() == "str",
        _ => checker.semantic().match_builtin_expr(dtype, "str"),
    };
    (astype.attr.as_str() == "astype" && is_text)
        .then(|| checker.slice(value_range(checker, astype)))
}

/// The unit in a text such as `" days"`.
fn unit_in_text(text: &Expr) -> Option<&'static str> {
    let text = text.as_string_literal_expr()?.value.to_str();
    match text.strip_prefix(' ').unwrap_or(text) {
        "D" | "day" | "days" => Some("D"),
        "h" | "hour" | "hours" => Some("h"),
        "min" | "minute" | "minutes" => Some("min"),
        "s" | "second" | "seconds" => Some("s"),
        _ => None,
    }
}
