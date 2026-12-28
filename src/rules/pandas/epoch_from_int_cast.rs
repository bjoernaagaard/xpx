use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprAttribute, ExprBinOp, Number, Operator};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{has_comment, isolated_module_member, method_call, qualified_in, value_range};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/epoch-from-int-cast",
    name: "epoch-from-int-cast",
    pack: Pack::Pandas,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Subtract the epoch and divide by a `pd.Timedelta` instead of casting to an int.",
};

/// Check a division such as `df["time"].astype("int64") // 10**9`.
pub fn check<'a>(checker: &mut Checker<'a>, binary: &'a ExprBinOp) {
    let operator = match binary.op {
        Operator::FloorDiv => "//",
        Operator::Div => "/",
        _ => return,
    };
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(cast) = Cast::from_expr(checker, &binary.left) else {
        return;
    };
    let unit = match power_of_ten(&binary.right) {
        Some(9) => "1s",
        Some(6) => "1ms",
        // A cast of numbers is often divided by 1,000 for other reasons.
        Some(3) if !cast.is_plain_integer => "1us",
        _ => return,
    };
    let dates = value_range(checker, cast.dates);
    let epoch =
        |timestamp: &str| format!("({} - {timestamp}(\"1970-01-01\"))", checker.slice(dates));
    let outcome = if cast.is_plain_integer {
        "this cast no longer gives nanoseconds"
    } else {
        "this no longer counts nanoseconds"
    };
    let message = format!(
        "Datetimes default to microseconds in pandas 3, so {outcome}. Write {} {operator} \
         pd.Timedelta(\"{unit}\").",
        epoch("pd.Timestamp")
    );
    // A difference of two dates is a duration, which has no epoch.
    let is_duration =
        matches!(cast.dates.value.as_ref(), Expr::BinOp(inner) if inner.op == Operator::Sub);
    let fix = (!is_duration)
        .then(|| {
            let (timestamp, timestamp_import) =
                isolated_module_member(checker, "pandas", "pd", "Timestamp")?;
            let (timedelta, timedelta_import) =
                isolated_module_member(checker, "pandas", "pd", "Timedelta")?;
            let rest = TextRange::new(dates.end(), binary.left.end());
            if has_comment(checker, rest) || has_comment(checker, binary.right.range()) {
                return None;
            }
            let import = timestamp_import.combine(timedelta_import);
            Some(
                Fix::unsafe_edits(
                    Edit::range_replacement(epoch(&timestamp), binary.left.range()),
                    [Edit::range_replacement(
                        format!("{timedelta}(\"{unit}\")"),
                        binary.right.range(),
                    )]
                    .into_iter()
                    .chain(import.edit),
                )
                .isolate(import.isolation),
            )
        })
        .flatten();
    checker.report_full(&RULE, RULE.severity, binary.range(), message, fix);
}

/// A cast of dates to a number.
struct Cast<'a> {
    /// The attribute after the dates, such as `df["time"].astype` or `index.asi8`.
    dates: &'a ExprAttribute,
    /// `true` for `astype("int64")` and `view("int64")`, which numbers have too.
    is_plain_integer: bool,
}

impl<'a> Cast<'a> {
    fn from_expr(checker: &Checker<'a>, expr: &'a Expr) -> Option<Self> {
        if let Expr::Attribute(attr) = expr {
            return (attr.attr.as_str() == "asi8").then_some(Self {
                dates: attr,
                is_plain_integer: false,
            });
        }
        let Expr::Call(call) = expr else {
            return None;
        };
        let (attr, arguments) = method_call(expr)?;
        let ([dtype], []) = (call.arguments.args.as_ref(), arguments.keywords.as_ref()) else {
            return None;
        };
        let is_dtype =
            |builtin, texts: &[&str], numpy| is_dtype(checker, dtype, builtin, texts, numpy);
        match (attr.attr.as_str(), attr.value.as_ref()) {
            ("astype" | "view", _) if is_dtype("int", &["int64", "int", "i8"], "int64") => {
                Some(Self {
                    dates: attr,
                    is_plain_integer: true,
                })
            }
            ("astype", Expr::Attribute(values))
                if values.attr.as_str() == "values"
                    && is_dtype("float", &["float", "float64", "f8"], "float64") =>
            {
                Some(Self {
                    dates: values,
                    is_plain_integer: false,
                })
            }
            _ => None,
        }
    }
}

/// Returns `true` for the builtin type, one of the texts, or the member of `NumPy`.
fn is_dtype<'a>(
    checker: &Checker<'a>,
    dtype: &'a Expr,
    builtin: &str,
    texts: &[&str],
    numpy: &str,
) -> bool {
    match dtype {
        Expr::StringLiteral(text) => texts.contains(&text.value.to_str()),
        _ => {
            checker.semantic().match_builtin_expr(dtype, builtin)
                || qualified_in(checker, dtype, "numpy")
                    .is_some_and(|name| name.segments() == ["numpy", numpy])
        }
    }
}

/// The exponent of `10**9`, `1e9` or `1_000_000_000`, for the exponents 3, 6 and 9.
fn power_of_ten(expr: &Expr) -> Option<u8> {
    let integer = |expr: &Expr| match expr {
        Expr::NumberLiteral(number) => match &number.value {
            Number::Int(value) => value.as_u64(),
            _ => None,
        },
        _ => None,
    };
    match expr {
        Expr::BinOp(power) if power.op == Operator::Pow && integer(&power.left) == Some(10) => {
            integer(&power.right)
                .and_then(|exponent| u8::try_from(exponent).ok())
                .filter(|exponent| matches!(exponent, 3 | 6 | 9))
        }
        Expr::NumberLiteral(number) => {
            let exponents = [(3, 1e3), (6, 1e6), (9, 1e9)];
            exponents
                .into_iter()
                .find(|(exponent, value)| match &number.value {
                    Number::Int(found) => found.as_u64() == Some(10_u64.pow(u32::from(*exponent))),
                    Number::Float(found) => found.total_cmp(value).is_eq(),
                    Number::Complex { .. } => false,
                })
                .map(|(exponent, _)| exponent)
        }
        _ => None,
    }
}
