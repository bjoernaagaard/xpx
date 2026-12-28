use ruff_python_ast::helpers::{any_over_body, any_over_expr, any_over_stmt};
use ruff_python_ast::{Arguments, Expr, ExprCall, Number, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{lists_every_argument, method_call};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/integer-lag-on-datetime-index",
    name: "integer-lag-on-datetime-index",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Put rows on a complete calendar grid before a lag or a window that counts rows.",
};

/// Check a call to `shift`, `rolling`, `diff`, `pct_change` or `ewm`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(method) = call.func.as_ref() else {
        return;
    };
    let Some(message) = row_count_message(method.attr.as_str(), &call.arguments) else {
        return;
    };
    if has_uneven_times(checker) {
        checker.report(&RULE, call.range(), message);
    }
}

/// Returns `true` if a function around the call, or the module of a call outside a function, orders
/// rows by time and leaves the gaps.
fn has_uneven_times(checker: &Checker<'_>) -> bool {
    let mut functions = checker
        .semantic()
        .current_statements()
        .filter(|statement| statement.is_function_def_stmt())
        .peekable();
    if functions.peek().is_none() {
        return Code::Module(checker.module_body()).has_uneven_times();
    }
    functions.any(|function| Code::Function(function).has_uneven_times())
}

/// The message for a call that counts rows, or `None` for one that counts calendar time.
fn row_count_message(method: &str, arguments: &Arguments) -> Option<&'static str> {
    // Unpacked arguments can hold `freq`, `on` or `times`.
    if !lists_every_argument(arguments) {
        return None;
    }
    let lacks = |keyword: &str| arguments.find_keyword(keyword).is_none();
    match method {
        "shift" => (lacks("freq") && arguments.args.len() < 2 && counts_periods(arguments))
            .then_some(
                "Integer .shift() on a time-ordered frame counts rows, not calendar time, so \
                 missing timestamps silently shift across gaps. Reindex to a complete calendar \
                 grid with .asfreq(...) or .resample(...) first, or pass freq= (for example \
                 .shift(1, freq=\"h\")).",
            ),
        "rolling" => (lacks("on")
            && arguments
                .find_argument_value("window", 0)
                .is_some_and(is_integer))
        .then_some(
            "Integer .rolling() on a time-ordered frame counts rows, not calendar time, so missing \
             timestamps stretch the window across gaps. Reindex to a complete calendar grid with \
             .asfreq(...) or .resample(...) first, or pass a time offset (for example \
             .rolling(\"24h\")).",
        ),
        "diff" | "pct_change" => (lacks("freq") && counts_periods(arguments)).then_some(
            "Integer .diff() or .pct_change() on a time-ordered frame counts rows, not calendar \
             time, so missing timestamps silently compute changes across gaps. Reindex to a \
             complete calendar grid with .asfreq(...) or .resample(...) first, or pass freq= to \
             .pct_change().",
        ),
        "ewm" => lacks("times").then_some(
            ".ewm() without times= on a time-ordered frame decays weights by row count, not \
             elapsed calendar time, so gaps distort the smoothing decay. Reindex with .asfreq(...) \
             or .resample(...) first, or pass halflife=<offset> with times=.",
        ),
        _ => None,
    }
}

/// Returns `true` for `()`, `(2)`, `(-1)` and `(periods=2)`.
fn counts_periods(arguments: &Arguments) -> bool {
    arguments.is_empty()
        || arguments
            .find_argument_value("periods", 0)
            .is_some_and(|periods| match periods {
                Expr::UnaryOp(unary) => is_integer(&unary.operand),
                _ => is_integer(periods),
            })
}

fn is_integer(expr: &Expr) -> bool {
    matches!(expr, Expr::NumberLiteral(number) if matches!(number.value, Number::Int(_)))
}

/// The code that has to show how the rows are ordered.
#[derive(Clone, Copy)]
enum Code<'a> {
    Function(&'a Stmt),
    Module(&'a [Stmt]),
}

impl Code<'_> {
    fn any(self, is_wanted: impl FnMut(&Expr) -> bool) -> bool {
        match self {
            Self::Function(function) => any_over_stmt(function, is_wanted),
            Self::Module(body) => any_over_body(body, is_wanted),
        }
    }

    /// Returns `true` if the code orders rows by time and never fills the gaps between them.
    fn has_uneven_times(self) -> bool {
        self.orders_by_time()
            && !self.any(|expr| calls_method(expr, &["asfreq", "resample", "reindex"]))
    }

    fn orders_by_time(self) -> bool {
        self.any(|expr| {
            identifier(expr) == Some("DatetimeIndex")
                || calls_method(expr, &["tz_localize", "tz_convert"])
                || sets_time_index(expr)
        }) || (self.passes("parse_dates") && self.passes("index_col"))
            || (self.any(|expr| calls_method(expr, &["set_index"]) || sorts_by_time(expr))
                && self.makes_times())
    }

    fn makes_times(self) -> bool {
        self.any(|expr| {
            matches!(
                identifier(expr),
                Some("to_datetime" | "date_range" | "bdate_range" | "Timestamp" | "Timedelta")
            )
        }) || self.passes("parse_dates")
    }

    fn passes(self, keyword: &str) -> bool {
        self.any(|expr| {
            matches!(expr, Expr::Call(call) if call.arguments.find_keyword(keyword).is_some())
        })
    }
}

fn identifier(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Name(name) => Some(name.id.as_str()),
        Expr::Attribute(attr) => Some(attr.attr.as_str()),
        _ => None,
    }
}

fn calls_method(expr: &Expr, methods: &[&str]) -> bool {
    method_call(expr).is_some_and(|(attr, _)| methods.contains(&attr.attr.as_str()))
}

/// Returns `true` for `df.set_index("day")`.
fn sets_time_index(expr: &Expr) -> bool {
    method_call(expr).is_some_and(|(attr, arguments)| {
        attr.attr.as_str() == "set_index"
            && arguments
                .args
                .first()
                .is_some_and(|label| is_time_label(label) || is_text(label, "period"))
    })
}

/// Returns `true` for `df.sort_values("day")` and `df.sort_values(by=["shop", "day"])`.
fn sorts_by_time(expr: &Expr) -> bool {
    method_call(expr).is_some_and(|(attr, arguments)| {
        attr.attr.as_str() == "sort_values"
            && arguments
                .iter_source_order()
                .any(|argument| any_over_expr(argument.value(), is_time_label))
    })
}

fn is_time_label(expr: &Expr) -> bool {
    [
        "date",
        "ds",
        "day",
        "time",
        "timestamp",
        "datetime",
        "ts",
        "dt",
    ]
    .iter()
    .any(|label| is_text(expr, label))
}

fn is_text(expr: &Expr, text: &str) -> bool {
    matches!(expr, Expr::StringLiteral(literal) if literal.value.to_str() == text)
}
