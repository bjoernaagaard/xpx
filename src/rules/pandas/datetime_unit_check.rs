use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::any_over_body;
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{CmpOp, Expr, ExprAttribute, ExprCall, ExprCompare};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    has_comment, has_name_word, is_repeatable_receiver, isolated_module_member, method_call,
    qualified_in, replacement, value_range,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/datetime-unit-check",
    name: "datetime-unit-check",
    pack: Pack::Pandas,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Test for datetimes of any unit, because pandas 3 stores microseconds by default.",
};

struct Finding {
    range: TextRange,
    message: String,
    fix: Option<Fix>,
}

/// Check a comparison or a call.
pub fn check<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let findings = match expr {
        Expr::Compare(compare) => compared_dtype(checker, compare).into_iter().collect(),
        Expr::Call(call) => match call.func.as_ref() {
            Expr::Attribute(attr) if attr.attr.as_str() == "select_dtypes" => {
                selected_dtypes(checker, call)
            }
            _ => nanosecond_test(checker, call).into_iter().collect(),
        },
        _ => return,
    };
    if findings.is_empty() || makes_nanoseconds(checker) {
        return;
    }
    for Finding {
        range,
        message,
        fix,
    } in findings
    {
        checker.report_full(&RULE, RULE.severity, range, message, fix);
    }
}

/// Returns `true` if the file casts to nanoseconds itself, so a test for that unit can be right.
fn makes_nanoseconds(checker: &Checker<'_>) -> bool {
    any_over_body(checker.module_body(), |expr| {
        let Some((attr, arguments)) = method_call(expr) else {
            return false;
        };
        let (name, unit) = match attr.attr.as_str() {
            "as_unit" => ("unit", "ns"),
            "astype" => ("dtype", "datetime64[ns]"),
            _ => return false,
        };
        matches!(
            arguments.find_argument_value(name, 0),
            Some(Expr::StringLiteral(text)) if text.value.to_str() == unit
        )
    })
}

#[derive(Clone, Copy)]
enum NanosecondDtype<'a> {
    /// `"datetime64[ns]"`
    Naive,
    /// `"datetime64[ns, UTC]"`, with the time zone.
    Zoned(&'a str),
}

impl<'a> NanosecondDtype<'a> {
    fn from_text(expr: &'a Expr) -> Option<Self> {
        let Expr::StringLiteral(text) = expr else {
            return None;
        };
        let text = text.value.to_str();
        if matches!(text, "datetime64[ns]" | "M8[ns]" | "<M8[ns]") {
            return Some(Self::Naive);
        }
        let zone = text.strip_prefix("datetime64[ns, ")?.strip_suffix(']')?;
        (!zone.is_empty() && !zone.contains(['"', '\'', '\\'])).then_some(Self::Zoned(zone))
    }
}

/// `np.dtype("datetime64[ns]")`.
fn is_numpy_nanoseconds<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    let ([dtype], []) = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return false;
    };
    matches!(
        NanosecondDtype::from_text(dtype),
        Some(NanosecondDtype::Naive)
    ) && qualified_in(checker, &call.func, "numpy")
        .is_some_and(|name| name.segments() == ["numpy", "dtype"])
}

/// How a comparison reads the dtype. The attribute is `x.dtype` or `x.dtypes`.
enum Tested<'a> {
    /// `x.dtype`
    Dtype(&'a ExprAttribute),
    /// `str(x.dtype)` or `x.dtype.name`
    Text(&'a ExprAttribute),
    /// `df.dtypes`
    Frame,
}

fn tested<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<Tested<'a>> {
    let dtype = |expr: &'a Expr| match expr {
        Expr::Attribute(attr) if attr.attr.as_str() == "dtype" => Some(attr),
        _ => None,
    };
    match expr {
        Expr::Attribute(attr) => match attr.attr.as_str() {
            "dtype" => Some(Tested::Dtype(attr)),
            "dtypes" => Some(Tested::Frame),
            "name" => dtype(&attr.value).map(Tested::Text),
            _ => None,
        },
        Expr::Call(call) if checker.semantic().match_builtin_expr(&call.func, "str") => {
            match (
                call.arguments.args.as_ref(),
                call.arguments.keywords.as_ref(),
            ) {
                ([value], []) => dtype(value).map(Tested::Text),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Returns `true` for a column such as `df["time"]`, or a name such as `series`, `utc_col` or
/// `index`. Another value can be a `NumPy` array, which keeps the unit that it was made with.
fn is_pandas_like(expr: &Expr) -> bool {
    match expr {
        Expr::Subscript(subscript) => !matches!(
            subscript.value.as_ref(),
            Expr::Attribute(attr) if matches!(attr.attr.as_str(), "values" | "array")
        ),
        _ => has_name_word(
            expr,
            &[
                "df", "frame", "series", "ser", "col", "column", "index", "idx",
            ],
        ),
    }
}

/// `df["time"].dtype == "datetime64[ns]"` and similar.
fn compared_dtype<'a>(checker: &Checker<'a>, compare: &'a ExprCompare) -> Option<Finding> {
    let (left, op, right) = compare.as_single()?;
    let is_equal = match op {
        CmpOp::Eq => true,
        CmpOp::NotEq => false,
        _ => return None,
    };
    let tested = tested(checker, left)?;
    let dtype = match NanosecondDtype::from_text(right) {
        Some(dtype) => dtype,
        None if matches!(tested, Tested::Dtype(_)) && is_numpy_nanoseconds(checker, right) => {
            NanosecondDtype::Naive
        }
        None => return None,
    };
    let (attr, is_text) = match tested {
        Tested::Dtype(attr) => (Some(attr), false),
        Tested::Text(attr) => (Some(attr), true),
        Tested::Frame => (None, true),
    };
    if attr.is_some_and(|attr| !is_pandas_like(&attr.value)) {
        return None;
    }
    let range = compare.range();
    let (attr, zone) = match (attr, dtype) {
        (Some(attr), NanosecondDtype::Naive) => (attr, None),
        (Some(attr), NanosecondDtype::Zoned(zone)) if !is_text => (attr, Some(zone)),
        _ => {
            return Some(Finding {
                range,
                message: "Datetimes default to microseconds in pandas 3, so this test for a \
                          nanosecond dtype no longer holds for them. Call \
                          pd.api.types.is_datetime64_any_dtype, or is_datetime64_dtype for columns \
                          without a time zone."
                    .to_string(),
                fix: None,
            });
        }
    };

    let column = checker.slice(value_range(checker, attr));
    let outcome = match (is_text, zone, is_equal) {
        (true, ..) => "test for a nanosecond dtype no longer holds",
        (false, Some(_), _) => "comparison with a nanosecond dtype no longer holds",
        (false, None, true) => "comparison with a nanosecond dtype is False",
        (false, None, false) => "comparison with a nanosecond dtype is True",
    };
    let scope = if zone.is_none() && (is_text || is_equal) {
        ", which is True for every unit"
    } else {
        ""
    };
    let advice = any_unit_test(column, zone, is_equal, "pd.api", "pd.DatetimeTZDtype");
    Some(Finding {
        range,
        message: format!(
            "Datetimes default to microseconds in pandas 3, so this {outcome} for them. Write \
             {advice}{scope}."
        ),
        fix: compared_dtype_fix(checker, compare, attr, zone, is_equal),
    })
}

fn compared_dtype_fix(
    checker: &Checker<'_>,
    compare: &ExprCompare,
    attr: &ExprAttribute,
    zone: Option<&str>,
    is_equal: bool,
) -> Option<Fix> {
    // The test for a time zone reads the column twice.
    if has_comment(checker, compare.range())
        || (zone.is_some() && !is_repeatable_receiver(&attr.value))
    {
        return None;
    }
    let member = if zone.is_some() {
        "DatetimeTZDtype"
    } else {
        "api"
    };
    let (function, import) = isolated_module_member(checker, "pandas", "pd", member)?;
    let column = checker.slice(value_range(checker, attr));
    Some(
        Fix::unsafe_edits(
            Edit::range_replacement(
                any_unit_test(column, zone, is_equal, &function, &function),
                compare.range(),
            ),
            import.edit,
        )
        .isolate(import.isolation),
    )
}

/// The test for datetimes of every unit. `api` and `zone_dtype` are the names of `pandas.api` and
/// `pandas.DatetimeTZDtype`.
fn any_unit_test(
    column: &str,
    zone: Option<&str>,
    is_equal: bool,
    api: &str,
    zone_dtype: &str,
) -> String {
    let not = if is_equal { "" } else { "not " };
    match zone {
        Some(zone) => format!(
            "{not}(isinstance({column}.dtype, {zone_dtype}) and str({column}.dtype.tz) == \
             \"{zone}\")"
        ),
        None => format!("{not}{api}.types.is_datetime64_dtype({column})"),
    }
}

/// `pd.api.types.is_datetime64_ns_dtype(df["time"])`.
fn nanosecond_test<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> Option<Finding> {
    let name = qualified_in(checker, &call.func, "pandas")?;
    if *name.segments().last()? != "is_datetime64_ns_dtype" {
        return None;
    }
    let fix = match call.func.as_ref() {
        Expr::Attribute(attr) => replacement(
            checker,
            attr.attr.range(),
            "is_datetime64_any_dtype".to_string(),
        ),
        function => isolated_module_member(checker, "pandas", "pd", "api").map(|(api, import)| {
            Fix::unsafe_edits(
                Edit::range_replacement(
                    format!("{api}.types.is_datetime64_any_dtype"),
                    function.range(),
                ),
                import.edit,
            )
            .isolate(import.isolation)
        }),
    };
    Some(Finding {
        range: call.range(),
        message: format!(
            "Datetimes default to microseconds in pandas 3, so this test for a nanosecond dtype no \
             longer holds for them. Write pd.api.types.is_datetime64_any_dtype({}).",
            checker.slice(call.arguments.inner_range())
        ),
        fix,
    })
}

/// Each nanosecond dtype in `df.select_dtypes(include=["datetime64[ns]", "number"])`.
fn selected_dtypes<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> Vec<Finding> {
    let mut texts = ArgumentTexts::default();
    texts.visit_arguments(&call.arguments);
    texts
        .0
        .into_iter()
        .filter_map(|text| {
            let (dtype, scope) = match NanosecondDtype::from_text(text)? {
                NanosecondDtype::Naive => ("\"datetime64\"", ""),
                NanosecondDtype::Zoned(_) => (
                    "\"datetimetz\"",
                    ", which selects every column with a time zone",
                ),
            };
            Some(Finding {
                range: text.range(),
                message: format!(
                    "Datetimes default to microseconds in pandas 3, so select_dtypes with a \
                     nanosecond dtype selects none of them. Write {dtype}{scope}."
                ),
                fix: replacement(checker, text.range(), dtype.to_string()),
            })
        })
        .collect()
}

/// The text literals among the arguments of a call, without those of a nested call.
#[derive(Default)]
struct ArgumentTexts<'a>(Vec<&'a Expr>);

impl<'a> Visitor<'a> for ArgumentTexts<'a> {
    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::StringLiteral(_) => self.0.push(expr),
            Expr::Call(_) => {}
            _ => visitor::walk_expr(self, expr),
        }
    }
}
