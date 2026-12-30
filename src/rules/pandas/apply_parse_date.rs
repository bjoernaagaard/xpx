use ruff_python_ast::Expr;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, ValueCallback, ValueLambda, isolated_module_member, qualified_in, receiver_source,
    report_rewrite,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/apply-parse-date",
    name: "apply-parse-date",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Parse the whole column with `pd.to_datetime` instead of one text at a time.",
};

pub(super) fn check<'a>(checker: &mut Checker<'a>, site: &ValueCallback<'a>) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let finding = if let Some(function) = site.function() {
        parsed_without_options(checker, site, function)
    } else if let Some(lambda) = site.lambda {
        parsed_with_options(checker, site, lambda)
    } else {
        None
    };
    if let Some((message, rewrite)) = finding {
        report_rewrite(checker, &RULE, site.call, message, rewrite);
    }
}

type Finding = (String, Option<Rewrite>);

/// `pd.Timestamp`, `parser.parse`, or `pd.to_datetime` in a lambda. `apply-known-function` reports
/// a bare `pd.to_datetime`.
fn parsed_without_options<'a>(
    checker: &Checker<'a>,
    site: &ValueCallback<'a>,
    function: &'a Expr,
) -> Option<Finding> {
    let is_pandas_parser =
        qualified_in(checker, function, "pandas").is_some_and(|name| match name.segments() {
            ["pandas", "Timestamp"] => true,
            ["pandas", "to_datetime"] => site.lambda.is_some(),
            _ => false,
        });
    let is_dateutil_parser = || {
        qualified_in(checker, function, "dateutil")
            .is_some_and(|name| name.segments() == ["dateutil", "parser", "parse"])
    };
    if !site.runs_per_value() || !(is_pandas_parser || is_dateutil_parser()) {
        return None;
    }
    let column = receiver_source(checker, site.call);
    Some((
        format!(
            "This parses one text at a time. Write pd.to_datetime({column}) on the whole column."
        ),
        to_datetime(checker, column, ""),
    ))
}

/// `datetime.strptime(v, "%Y")` or `pd.to_datetime(v, format="%Y")` in a lambda.
fn parsed_with_options<'a>(
    checker: &Checker<'a>,
    site: &ValueCallback<'a>,
    lambda: ValueLambda<'a>,
) -> Option<Finding> {
    let Expr::Call(call) = lambda.body else {
        return None;
    };
    let (value, options) = call.arguments.args.split_first()?;
    if !lambda.is_parameter(value)
        || options
            .iter()
            .any(|option| lambda.mentions_parameter(option))
        || call
            .arguments
            .keywords
            .iter()
            .any(|keyword| lambda.mentions_parameter(&keyword.value))
    {
        return None;
    }
    let column = receiver_source(checker, site.call);
    if qualified_in(checker, &call.func, "pandas")
        .is_some_and(|name| name.segments() == ["pandas", "to_datetime"])
    {
        let (text, _) = lambda.body_on_column(checker, column);
        return Some((
            format!(
                "This parses one text at a time. Write pd.to_datetime({column}, ...) with the \
                 same arguments on the whole column."
            ),
            Some(Rewrite::from(text)),
        ));
    }
    let ([format], []) = (options, call.arguments.keywords.as_ref()) else {
        return None;
    };
    // `time.strptime` returns another type, so only `datetime.datetime` counts.
    if format.is_starred_expr()
        || qualified_in(checker, &call.func, "datetime")?.segments()
            != ["datetime", "datetime", "strptime"]
    {
        return None;
    }
    let format = format!(", format={}", checker.slice(format));
    Some((
        format!(
            "strptime parses one text at a time. Write pd.to_datetime({column}{format}) on the \
             whole column."
        ),
        to_datetime(checker, column, &format),
    ))
}

fn to_datetime(checker: &Checker<'_>, column: &str, options: &str) -> Option<Rewrite> {
    isolated_module_member(checker, "pandas", "pd", "to_datetime").map(|(function, import)| {
        Rewrite {
            text: format!("{function}({column}{options})"),
            import,
        }
    })
}
