use ruff_python_ast::helpers::is_const_false;
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ExprSubscript, Int, Number, UnaryOp};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    builtin_argument, chain_replacement, is_repeatable_receiver, parenthesized_if_multiline,
    range_in_parent, replacement, value_range,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/sort-then-head",
    name: "sort-then-head",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Find the lowest or highest rows without sorting everything.",
};

/// Check `df.sort_values("load").head(10)` and `df.sort_values("load").tail(10)`.
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(member) = call.func.as_ref() else {
        return;
    };
    let Some(sort) = Sort::from_expr(&member.value) else {
        return;
    };
    let arguments = &call.arguments;
    let Some(count) = arguments
        .find_argument_value("n", 0)
        .filter(|count| arguments.len() == 1 && !count.is_starred_expr())
    else {
        return;
    };
    // `head(-3)` keeps all but the last 3 rows, and `nsmallest(-3)` has no rows.
    let has_sign = matches!(count, Expr::UnaryOp(unary) if unary.op != UnaryOp::Not);
    let count = checker.slice(range_in_parent(checker, count, arguments.into()));
    let is_tail = member.attr.as_str() == "tail";
    let advice = match sort.key {
        _ if is_tail && has_sign => sort.last_rows(checker, Last::AllButFirst),
        _ if is_tail => sort.last_rows(checker, Last::Rows(count)),
        _ if has_sign => None,
        Key::Values if sort.is_ascending => Some(sort.write(
            checker,
            "nsmallest finds the values without sorting the whole column.",
            format!("nsmallest({count})"),
        )),
        Key::Column(column) => {
            let method = if sort.is_ascending {
                "nsmallest"
            } else {
                "nlargest"
            };
            Some(sort.write(
                checker,
                &format!("{method} finds the rows without sorting the whole frame."),
                format!("{method}({count}, {})", checker.slice(column)),
            ))
        }
        _ => None,
    };
    if let Some(advice) = advice {
        advice.report(checker, &sort, call.range());
    }
}

/// Check `df.sort_values("load").iloc[0]`, `df["load"].sort_values().values[0]` and
/// `sorted(df["load"])[0]`.
pub fn check_subscript<'a>(checker: &mut Checker<'a>, subscript: &'a ExprSubscript) {
    if !checker.is_rule_enabled(&RULE) || !subscript.ctx.is_load() {
        return;
    }
    let Some(place) = Place::from_index(&subscript.slice) else {
        return;
    };
    let Expr::Attribute(member) = subscript.value.as_ref() else {
        check_sorted(checker, subscript, place);
        return;
    };
    let Some(sort) = Sort::from_expr(&member.value) else {
        return;
    };
    let call = |problem: &str, method: &str| Advice {
        message: format!("{problem} Call {}.{method}().", sort.receiver(checker)),
        code: Some(format!("{method}()")),
    };
    let one_value = "This sorts the whole column to read one value.";
    let advice = match (member.attr.as_str(), place, sort.key) {
        ("iloc" | "values", Place::First, Key::Values) => {
            let method = if sort.is_ascending { "min" } else { "max" };
            Some(call(one_value, method))
        }
        ("index", Place::First, Key::Values) if sort.is_ascending => Some(call(
            "This sorts the whole column to read one label.",
            "idxmin",
        )),
        ("iloc", Place::Last, Key::Values) if sort.is_ascending => Some(sort.write(
            checker,
            "This sorts the whole column to read its last value, which is NaN when a value is \
             missing.",
            "max()".to_string(),
        )),
        ("iloc", Place::First, Key::Column(column)) => sort.first_row(checker, column),
        ("iloc", Place::Last, _) => sort.last_rows(checker, Last::Row),
        _ => None,
    };
    if let Some(advice) = advice {
        advice.report(checker, &sort, subscript.range());
    }
}

/// `sorted(df["load"])[0]` and `sorted(df["load"])[-1]`.
fn check_sorted<'a>(checker: &mut Checker<'a>, subscript: &'a ExprSubscript, place: Place) {
    let Some(column) = builtin_argument(checker, &subscript.value, "sorted").filter(|column| {
        matches!(
            column,
            Expr::Subscript(sub)
                if matches!(sub.slice.as_ref(), Expr::StringLiteral(_) | Expr::FString(_))
        )
    }) else {
        return;
    };
    let method = match place {
        Place::First => "min",
        Place::Last => "max",
    };
    let message = format!(
        "sorted builds a Python list of every value to read one. Write {}.{method}().",
        checker.slice(column)
    );
    let receiver = parenthesized_if_multiline(checker, column, column.range());
    let fix = replacement(checker, subscript.range(), format!("{receiver}.{method}()"));
    checker.report_full(&RULE, RULE.severity, subscript.range(), message, fix);
}

#[derive(Clone, Copy)]
enum Place {
    First,
    Last,
}

impl Place {
    /// The place that the index `0` or `-1` reads.
    fn from_index(index: &Expr) -> Option<Self> {
        let (number, wanted, place) = match index {
            Expr::UnaryOp(unary) if unary.op == UnaryOp::USub => {
                (unary.operand.as_ref(), Int::ONE, Self::Last)
            }
            _ => (index, Int::ZERO, Self::First),
        };
        matches!(
            number,
            Expr::NumberLiteral(number) if matches!(&number.value, Number::Int(value) if *value == wanted)
        )
        .then_some(place)
    }
}

struct Advice {
    message: String,
    /// Code to write after the receiver of the sort.
    code: Option<String>,
}

impl Advice {
    fn report(self, checker: &mut Checker<'_>, sort: &Sort<'_>, range: TextRange) {
        let fix = self
            .code
            .and_then(|code| chain_replacement(checker, sort.method, range.end(), code));
        checker.report_full(&RULE, RULE.severity, range, self.message, fix);
    }
}

/// `receiver.sort_values(key, ascending=...)`.
struct Sort<'a> {
    method: &'a ExprAttribute,
    key: Key<'a>,
    is_ascending: bool,
}

#[derive(Clone, Copy)]
enum Key<'a> {
    /// A column sorts by its own values.
    Values,
    /// `sort_values("load")`.
    Column(&'a Expr),
    /// Any other key, such as `sort_values(["k", "b"])` or `sort_values(by="load")`.
    Other(&'a Expr),
}

impl<'a> Sort<'a> {
    fn from_expr(expr: &'a Expr) -> Option<Self> {
        let call = expr.as_call_expr()?;
        let method = call.func.as_attribute_expr()?;
        if method.attr.as_str() != "sort_values" {
            return None;
        }
        let keywords = call.arguments.keywords.as_ref();
        let (key, options) = match (call.arguments.args.as_ref(), keywords) {
            ([], [by]) if by.arg.as_deref() == Some("by") => (Key::Other(&by.value), &[][..]),
            ([], _) => (Key::Values, keywords),
            ([column @ (Expr::StringLiteral(_) | Expr::FString(_))], _) => {
                (Key::Column(column), keywords)
            }
            ([key], []) => (Key::Other(key), keywords),
            _ => return None,
        };
        let is_ascending = match options {
            [] => true,
            [order]
                if order.arg.as_deref() == Some("ascending") && is_const_false(&order.value) =>
            {
                false
            }
            _ => return None,
        };
        Some(Self {
            method,
            key,
            is_ascending,
        })
    }

    fn receiver(&self, checker: &Checker<'a>) -> &'a str {
        checker.slice(value_range(checker, self.method))
    }

    fn write(&self, checker: &Checker<'a>, problem: &str, code: String) -> Advice {
        Advice {
            message: format!("{problem} Write {}.{code}.", self.receiver(checker)),
            code: Some(code),
        }
    }

    /// `iloc[df["load"].argmin()]`, to write after `df`.
    fn row(&self, checker: &Checker<'a>, column: &Expr, method: &str) -> String {
        format!(
            "iloc[{}[{}].{method}()]",
            self.receiver(checker),
            checker.slice(column)
        )
    }

    /// `df.sort_values("load").iloc[0]`. The advice names the frame twice, so it must be a name or
    /// an attribute.
    fn first_row(&self, checker: &Checker<'a>, column: &Expr) -> Option<Advice> {
        let frame = self.method.value.as_ref();
        if !matches!(frame, Expr::Name(_) | Expr::Attribute(_)) {
            return None;
        }
        let method = if self.is_ascending {
            "argmin"
        } else {
            "argmax"
        };
        let mut advice = self.write(
            checker,
            &format!("{method} finds the row without sorting the whole frame."),
            self.row(checker, column, method),
        );
        if !is_repeatable_receiver(frame) {
            advice.code = None;
        }
        Some(advice)
    }

    /// `df.sort_values("load").iloc[-1]` and `df.sort_values("load").tail(count)`.
    ///
    /// A descending sort ends with the lowest rows, which this advice does not find.
    fn last_rows(&self, checker: &Checker<'a>, wanted: Last<'_>) -> Option<Advice> {
        let (Key::Column(key) | Key::Other(key)) = self.key else {
            return None;
        };
        if !self.is_ascending {
            return None;
        }
        let row = self.row(checker, key, "argmax");
        let is_plain = matches!(self.key, Key::Column(Expr::StringLiteral(_)))
            && is_dotted_name(&self.method.value);
        match wanted {
            Last::Row if is_plain => {
                return Some(self.write(
                    checker,
                    "This sorts the whole frame to read its last row.",
                    row,
                ));
            }
            Last::Rows(count) if is_plain => {
                let code = format!("nlargest({count}, {})", checker.slice(key));
                return Some(Advice {
                    message: format!(
                        "This sorts the whole frame to read its last rows. Write {}.{code}, which \
                         lists them largest first.",
                        self.receiver(checker)
                    ),
                    code: Some(code),
                });
            }
            _ => {}
        }
        // Several columns have no `argmax`.
        let one_row = if matches!(key, Expr::List(_) | Expr::Tuple(_)) {
            String::new()
        } else {
            format!(", or {}.{row} for one row", self.receiver(checker))
        };
        Some(Advice {
            message: format!(
                "This sorts the whole frame to read its last rows. Call nlargest{one_row}."
            ),
            code: None,
        })
    }
}

#[derive(Clone, Copy)]
enum Last<'a> {
    /// `iloc[-1]`.
    Row,
    /// `tail(count)`.
    Rows(&'a str),
    /// `tail(-count)`, all rows but the first ones.
    AllButFirst,
}

fn is_dotted_name(expr: &Expr) -> bool {
    match expr {
        Expr::Name(_) => true,
        Expr::Attribute(attr) => is_dotted_name(&attr.value),
        _ => false,
    }
}
