use ruff_diagnostics::Fix;
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::helpers::{any_over_body, any_over_expr};
use ruff_python_ast::{Expr, Operator, Stmt, StmtFor};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Loop, builtin_argument, collecting_loop, is_arithmetic, is_name, is_repeatable_receiver,
    is_target_read_after, is_test_path, mentions_name, method_call, replacement, single_index,
    substitute,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/row-loop",
    name: "row-loop",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Compute on whole columns instead of looping over the rows of a frame.",
};

/// Check a `for` statement or a comprehension.
pub(super) fn check<'a>(checker: &mut Checker<'a>, pass: Loop<'a>) {
    if !checker.is_rule_enabled(&RULE) || is_test_path(checker.path()) {
        return;
    }
    match pass {
        Loop::For(statement) => {
            let Some(rows) = Rows::from_iterable(checker, &statement.iter) else {
                return;
            };
            if !rows.is_slow_statement(statement) {
                return;
            }
            let range = match rows.kind {
                RowKind::Number => statement.range(),
                _ => statement.iter.range(),
            };
            let fix = column_of_statement(checker, rows, statement);
            checker.report_full(&RULE, RULE.severity, range, rows.kind.message(), fix);
        }
        Loop::Comprehension(expr, clauses) => {
            for clause in clauses {
                let Some(rows) = Rows::from_iterable(checker, &clause.iter) else {
                    continue;
                };
                if !rows.is_slow_comprehension(expr, &clause.target) {
                    continue;
                }
                let is_whole = clauses.len() == 1 && !clause.is_async && clause.ifs.is_empty();
                let fix = is_whole
                    .then(|| column_of_comprehension(checker, rows, expr, &clause.target))
                    .flatten();
                checker.report_full(
                    &RULE,
                    RULE.severity,
                    clause.iter.range(),
                    rows.kind.message(),
                    fix,
                );
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RowKind {
    /// `(label, row)` from `df.iterrows()`.
    Series,
    /// `row` from `df.itertuples()`.
    Tuple,
    /// `row` from `df.to_dict("records")`.
    Record,
    /// `i` from `range(len(df))`.
    Number,
}

impl RowKind {
    fn message(self) -> &'static str {
        match self {
            Self::Series => {
                "iterrows() builds a Series for every row. Compute on whole columns instead, such \
                 as df[\"a\"] * df[\"w\"]. When each row has to become a Python object, loop over \
                 itertuples() or to_dict(\"records\")."
            }
            Self::Tuple | Self::Record => {
                "A loop over rows runs Python once per row. Compute on whole columns instead, such \
                 as df[\"a\"] * df[\"w\"]."
            }
            Self::Number => {
                "A loop over row numbers runs Python once per row. Compute on whole columns \
                 instead, such as df[\"a\"] * df[\"w\"]."
            }
        }
    }
}

/// An iterable that gives one item for each row of `frame`.
#[derive(Clone, Copy)]
struct Rows<'a> {
    frame: &'a Expr,
    kind: RowKind,
}

impl<'a> Rows<'a> {
    fn from_iterable(checker: &Checker<'_>, iterable: &'a Expr) -> Option<Self> {
        if let Some(length) = builtin_argument(checker, iterable, "range") {
            let frame = builtin_argument(checker, length, "len")?;
            return Some(Self {
                frame,
                kind: RowKind::Number,
            });
        }
        let (attr, arguments) = method_call(iterable)?;
        let kind = match attr.attr.as_str() {
            "iterrows" if arguments.is_empty() => RowKind::Series,
            "itertuples" => RowKind::Tuple,
            "to_dict"
                if arguments.len() == 1
                    && matches!(
                        arguments.find_argument_value("orient", 0),
                        Some(Expr::StringLiteral(orient)) if orient.value.to_str() == "records"
                    ) =>
            {
                RowKind::Record
            }
            _ => return None,
        };
        Some(Self {
            frame: &attr.value,
            kind,
        })
    }

    /// Returns `true` unless the loop turns rows into Python objects. `iterrows` is slow for that
    /// too.
    fn is_slow_statement(self, statement: &StmtFor) -> bool {
        let body = &statement.body;
        match self.kind {
            RowKind::Series => true,
            RowKind::Tuple | RowKind::Record => {
                !any_over_body(body, appends_tuple)
                    && !any_over_body(body, |expr| passes_row(expr, &statement.target))
            }
            RowKind::Number => {
                any_over_body(body, |expr| self.is_read_by_number(expr, &statement.target))
            }
        }
    }

    fn is_slow_comprehension(self, expr: &Expr, target: &Expr) -> bool {
        match self.kind {
            RowKind::Series => true,
            RowKind::Tuple | RowKind::Record => {
                let passes =
                    |element: &Expr| any_over_expr(element, |expr| passes_row(expr, target));
                match expr {
                    Expr::DictComp(comprehension) => {
                        !comprehension.key.as_deref().is_some_and(passes)
                            && !passes(&comprehension.value)
                    }
                    _ => element(expr).is_some_and(|element| {
                        !matches!(element, Expr::Dict(_) | Expr::Tuple(_) | Expr::Call(_))
                            && !passes(element)
                    }),
                }
            }
            RowKind::Number => false,
        }
    }

    fn is_frame(self, expr: &Expr) -> bool {
        ComparableExpr::from(expr) == ComparableExpr::from(self.frame)
    }

    /// `df.iloc[...]`, `df.loc[...]`, `df.at[...]`, `df.iat[...]` or `df["a"][i]`.
    ///
    /// The spec takes any `df[x][y]`, which is also how `rows[i][j]` reads a list of lists.
    fn is_read_by_number(self, expr: &Expr, target: &Expr) -> bool {
        let Expr::Subscript(subscript) = expr else {
            return false;
        };
        if let Expr::Attribute(indexer) = subscript.value.as_ref() {
            return matches!(indexer.attr.as_str(), "iloc" | "loc" | "at" | "iat")
                && self.is_frame(&indexer.value);
        }
        let (Some(number), Some((frame, column))) =
            (target.as_name_expr(), single_index(&subscript.value))
        else {
            return false;
        };
        let number = number.id.as_str();
        self.is_frame(frame)
            && mentions_name(&subscript.slice, number)
            && !mentions_name(column, number)
    }

    /// Source of `method` on the columns that `value` reads from one row, when it is arithmetic on
    /// columns with a text label: `row.a * row.w` -> `(df["a"] * df["w"]).sum()`.
    fn on_columns(
        self,
        checker: &Checker<'a>,
        value: &'a Expr,
        target: &Expr,
        method: &str,
    ) -> Option<String> {
        let row = match (self.kind, target) {
            (RowKind::Series, Expr::Tuple(pair)) => match pair.elts.as_slice() {
                [_, Expr::Name(row)] => row,
                _ => return None,
            },
            (RowKind::Series, _) => return None,
            (_, target) => target.as_name_expr()?,
        };
        let row = row.id.as_str();
        if !is_repeatable_receiver(self.frame)
            || !is_arithmetic(value, &|expr| self.label(checker, expr, row).is_some())
        {
            return None;
        }
        let frame = checker.slice(self.frame);
        let (text, reads) = substitute(checker, value, |expr| {
            self.label(checker, expr, row)
                .map(|label| format!("{frame}[{label}]"))
        });
        match (reads, self.label(checker, value, row)) {
            (0, _) => None,
            (_, Some(_)) => Some(format!("{text}.{method}()")),
            _ => Some(format!("({text}).{method}()")),
        }
    }

    /// Source of the label of the column that `expr` reads from the row `row`.
    fn label(self, checker: &Checker<'_>, expr: &Expr, row: &str) -> Option<String> {
        let label = match self.kind {
            RowKind::Tuple => {
                let attr = expr.as_attribute_expr()?;
                let name = attr.attr.as_str();
                // `Index` is the index, `_1` stands for a column whose label is no identifier,
                // and `count` and `index` are methods of a tuple.
                return (is_name(&attr.value, row)
                    && !name.starts_with('_')
                    && !matches!(name, "Index" | "count" | "index"))
                .then(|| format!("\"{name}\""));
            }
            RowKind::Series | RowKind::Record => {
                let (read, label) = single_index(expr)?;
                is_name(read, row).then_some(label)?
            }
            RowKind::Number => {
                let (values, last) = single_index(expr)?;
                if let Expr::Attribute(iloc) = values {
                    // `df["a"].iloc[i]`.
                    let (frame, label) = single_index(&iloc.value)?;
                    (iloc.attr.as_str() == "iloc" && self.is_frame(frame) && is_name(last, row))
                        .then_some(label)?
                } else {
                    // `df.iloc[i]["a"]`.
                    let (indexer, number) = single_index(values)?;
                    let iloc = indexer.as_attribute_expr()?;
                    (iloc.attr.as_str() == "iloc"
                        && self.is_frame(&iloc.value)
                        && is_name(number, row))
                    .then_some(last)?
                }
            }
        };
        label
            .is_string_literal_expr()
            .then(|| checker.slice(label).to_string())
    }
}

/// The element of a list, set or generator comprehension.
fn element(expr: &Expr) -> Option<&Expr> {
    match expr {
        Expr::ListComp(comprehension) => Some(&comprehension.elt),
        Expr::SetComp(comprehension) => Some(&comprehension.elt),
        Expr::Generator(comprehension) => Some(&comprehension.elt),
        _ => None,
    }
}

/// Returns `true` for `rows.append((a, b))`.
fn appends_tuple(expr: &Expr) -> bool {
    method_call(expr).is_some_and(|(append, arguments)| {
        append.attr.as_str() == "append" && arguments.args.iter().any(Expr::is_tuple_expr)
    })
}

/// Returns `true` for a call that gets the row or one of its values, unless the function only
/// collects, prints, converts or reduces values.
fn passes_row(expr: &Expr, target: &Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    let function = match call.func.as_ref() {
        Expr::Name(name) => name.id.as_str(),
        Expr::Attribute(attr) => attr.attr.as_str(),
        _ => "",
    };
    !is_plain_function(function)
        && call.arguments.iter_source_order().any(|argument| {
            any_over_expr(target, |part| {
                matches!(part, Expr::Name(name) if mentions_name(argument.value(), name.id.as_str()))
            })
        })
}

fn is_plain_function(name: &str) -> bool {
    matches!(
        name,
        "append"
            | "extend"
            | "add"
            | "update"
            | "insert"
            | "print"
            | "len"
            | "int"
            | "float"
            | "str"
            | "bool"
            | "round"
            | "abs"
            | "min"
            | "max"
            | "sum"
            | "tuple"
            | "list"
            | "set"
            | "dict"
            | "sorted"
            | "any"
            | "all"
            | "isinstance"
            | "getattr"
    )
}

/// `total += row.a` for each row -> `total += df["a"].sum()`, and a loop that only fills a list ->
/// `values = df["a"].tolist()`.
fn column_of_statement<'a>(
    checker: &Checker<'a>,
    rows: Rows<'a>,
    statement: &'a StmtFor,
) -> Option<Fix> {
    if let Some(collected) = collecting_loop(checker, statement) {
        let text = rows.on_columns(checker, collected.value, &statement.target, "tolist")?;
        return replacement(
            checker,
            TextRange::new(collected.empty.start(), statement.end()),
            text,
        );
    }
    let [Stmt::AugAssign(only)] = statement.body.as_slice() else {
        return None;
    };
    if only.op != Operator::Add
        || !only.target.is_name_expr()
        || statement.is_async
        || !statement.orelse.is_empty()
        || is_target_read_after(checker, statement)
    {
        return None;
    }
    let sum = rows.on_columns(checker, &only.value, &statement.target, "sum")?;
    let total = checker.slice(only.target.as_ref());
    replacement(checker, statement.range(), format!("{total} += {sum}"))
}

/// `sum(row.a for row in df.itertuples())` -> `df["a"].sum()`, and
/// `[row.a for row in df.itertuples()]` -> `df["a"].tolist()`.
fn column_of_comprehension<'a>(
    checker: &Checker<'a>,
    rows: Rows<'a>,
    expr: &'a Expr,
    target: &Expr,
) -> Option<Fix> {
    // A set would drop repeated values.
    if expr.is_set_comp_expr() {
        return None;
    }
    let element = element(expr)?;
    if let Some(parent) = checker.semantic().current_expression_parent()
        && builtin_argument(checker, parent, "sum")
            .is_some_and(|summed| summed.range() == expr.range())
    {
        let text = rows.on_columns(checker, element, target, "sum")?;
        return replacement(checker, parent.range(), text);
    }
    if !expr.is_list_comp_expr() {
        return None;
    }
    let text = rows.on_columns(checker, element, target, "tolist")?;
    replacement(checker, expr.range(), text)
}
