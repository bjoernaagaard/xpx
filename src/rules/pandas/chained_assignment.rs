use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, Number, Stmt, UnaryOp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    is_dict_name, is_mask, is_numpy_value, is_repeatable_receiver, mentions_name, range_in_parent,
    replacement, single_index,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/chained-assignment",
    name: "chained-assignment",
    pack: Pack::Pandas,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Assign to the frame in one step with `.loc`, because a chain writes to a copy.",
};

pub fn check<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    match stmt {
        Stmt::Assign(assign) => {
            for target in &assign.targets {
                check_target(checker, target, Some(&assign.value));
            }
        }
        Stmt::AnnAssign(assign) => check_target(checker, &assign.target, assign.value.as_deref()),
        Stmt::AugAssign(assign) => check_target(checker, &assign.target, None),
        Stmt::Expr(statement) => {
            if let Expr::Call(call) = statement.value.as_ref() {
                check_update(checker, call);
            }
        }
        _ => {}
    }
}

fn check_target<'a>(checker: &mut Checker<'a>, target: &'a Expr, value: Option<&'a Expr>) {
    let Some((inner, second)) = single_index(target) else {
        return;
    };
    let finding = match inner {
        Expr::Subscript(_) => single_index(inner).and_then(|(frame, first)| {
            let chain = Chain {
                target,
                frame,
                first,
                second,
            };
            let frame_source = checker.slice(range_in_parent(checker, frame, inner.into()));
            chain.check(checker, value, frame_source)
        }),
        Expr::Attribute(attr) => write_through_indexer(checker, attr, second)
            .or_else(|| write_through_attribute(checker, attr, second)),
        _ => None,
    };
    if let Some((message, text)) = finding {
        let fix = text.and_then(|text| replacement(checker, target.range(), text));
        checker.report_full(&RULE, RULE.severity, target.range(), message, fix);
    }
}

/// The message, and the text that replaces the target.
type Finding = (String, Option<String>);

/// The target `frame[first][second]`.
struct Chain<'a> {
    target: &'a Expr,
    frame: &'a Expr,
    first: &'a Expr,
    second: &'a Expr,
}

impl<'a> Chain<'a> {
    fn check(
        &self,
        checker: &Checker<'a>,
        value: Option<&Expr>,
        frame_source: &str,
    ) -> Option<Finding> {
        if is_dict_name(checker, self.frame) || is_numpy_value(checker, self.frame) {
            return None;
        }
        if let Expr::Attribute(attr) = self.frame
            && is_indexer(attr)
        {
            return if attr.attr.as_str() == "loc" && is_text(self.second) {
                let owner = checker.slice(range_in_parent(checker, &attr.value, attr.into()));
                Some(one_loc_call(checker, owner, self.first, self.second))
            } else {
                self.other_chain()
            };
        }
        match (is_text(self.first), is_text(self.second)) {
            // More often a nested dict.
            (true, true) => None,
            // A slice of a column selects by position and `.loc` by label.
            (true, false) if self.second.is_slice_expr() => self.other_chain(),
            (true, false) if value.is_some_and(is_container_display) => None,
            (true, false) => Some(one_loc_call(checker, frame_source, self.second, self.first)),
            (false, true) if holds_mask(checker, self.first) => {
                Some(one_loc_call(checker, frame_source, self.first, self.second))
            }
            (false, false) if self.first.is_name_expr() && holds_mask(checker, self.second) => {
                Some(one_loc_call(checker, frame_source, self.second, self.first))
            }
            // More often a list or a dict of dicts, as in `rows[0]["name"]`.
            _ if is_plain_key(self.first)
                && (is_text(self.second) || is_plain_key(self.second)) =>
            {
                None
            }
            _ => self.other_chain(),
        }
    }

    /// Any other chain that has a text label.
    fn other_chain(&self) -> Option<Finding> {
        any_over_expr(self.target, is_text).then(|| {
            (
                "Chained assignment writes to a copy under copy-on-write, so the frame keeps its \
                 old values. Select the rows and the column in one .loc call."
                    .to_string(),
                None,
            )
        })
    }
}

fn one_loc_call(checker: &Checker<'_>, frame: &str, rows: &Expr, column: &Expr) -> Finding {
    let text = format!(
        "{frame}.loc[{}, {}]",
        checker.slice(rows),
        checker.slice(column)
    );
    (
        format!(
            "Chained assignment writes to a copy under copy-on-write, so the frame keeps its old \
             values. Assign to {text} instead."
        ),
        // A function gets the column in the chain and the whole frame in the `.loc` call.
        (!rows.is_lambda_expr()).then_some(text),
    )
}

/// `df["a"].loc[rows]`, `.at[row]`, `.iloc[position]` or `.iat[position]`.
fn write_through_indexer<'a>(
    checker: &Checker<'a>,
    attr: &'a ExprAttribute,
    rows: &'a Expr,
) -> Option<Finding> {
    let (frame, column) = single_index(&attr.value)?;
    if !is_indexer(attr)
        || !is_text(column)
        || is_dict_name(checker, frame)
        || is_numpy_value(checker, frame)
    {
        return None;
    }
    let source = checker.slice(range_in_parent(checker, frame, attr.value.as_ref().into()));
    let (rows_source, column_source) = (checker.slice(rows), checker.slice(column));
    let copied = format!("{source}[{column_source}] is a copy under copy-on-write, so this write");
    if matches!(attr.attr.as_str(), "loc" | "at") {
        let text = format!("{source}.loc[{rows_source}, {column_source}]");
        return Some((
            format!("{copied} never reaches the frame. Assign to {text} instead."),
            (!rows.is_lambda_expr()).then_some(text),
        ));
    }
    let text = format!("{source}.loc[{source}.index[{rows_source}], {column_source}]");
    Some((
        format!("{copied} never reaches the frame. Write {text}."),
        (is_repeatable_receiver(frame) && !rows.is_lambda_expr()).then_some(text),
    ))
}

/// `df.a[mask]`, where the mask reads `df`.
fn write_through_attribute(
    checker: &Checker<'_>,
    attr: &ExprAttribute,
    rows: &Expr,
) -> Option<Finding> {
    let Expr::Name(frame) = attr.value.as_ref() else {
        return None;
    };
    let (frame, column) = (frame.id.as_str(), attr.attr.as_str());
    if is_indexer(attr)
        || matches!(frame, "self" | "cls")
        || matches!(
            column,
            "values" | "index" | "columns" | "T" | "str" | "dt" | "cat"
        )
        || !is_mask(rows)
        || !mentions_name(rows, frame)
    {
        return None;
    }
    let text = format!("{frame}.loc[{}, \"{column}\"]", checker.slice(rows));
    Some((
        format!(
            "This writes to a copy under copy-on-write, so the frame keeps its old values. Assign \
             to {text} instead."
        ),
        Some(text),
    ))
}

/// The statement `df["a"].update(other)` or `df[["a", "b"]].update(other)`.
fn check_update<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return;
    };
    let Some((frame, column)) = single_index(&attr.value) else {
        return;
    };
    let source = checker.slice(range_in_parent(checker, frame, attr.value.as_ref().into()));
    // `state["seen"].update(extra)` is how code updates a dict of dicts.
    let is_frame = !is_numpy_value(checker, frame)
        && (column.is_list_expr()
            || (is_text(column) && is_frame_name(source) && !is_dict_name(checker, frame)));
    if attr.attr.as_str() != "update" || !is_frame {
        return;
    }
    let message = format!(
        "{source}[{}] is a copy under copy-on-write, so update changes the copy and the frame \
         keeps its old values. Call {source}.update with a frame, or assign the column.",
        checker.slice(column)
    );
    checker.report(&RULE, call.range(), message);
}

/// Returns `true` for `df`, `frame`, `sales_df`, `df_2`, `frame1` and similar.
fn is_frame_name(source: &str) -> bool {
    let source = source.to_ascii_lowercase();
    ["df", "frame"].iter().any(|word| {
        source.match_indices(word).any(|(start, _)| {
            let before = source[..start].chars().next_back();
            let after = source[start + word.len()..].chars().next();
            before.is_none_or(|c| c == '_') && after.is_none_or(|c| c == '_' || c.is_ascii_digit())
        })
    })
}

fn is_indexer(attr: &ExprAttribute) -> bool {
    matches!(attr.attr.as_str(), "loc" | "iloc" | "at" | "iat")
}

fn is_text(expr: &Expr) -> bool {
    matches!(expr, Expr::StringLiteral(_) | Expr::FString(_))
}

fn is_plain_key(expr: &Expr) -> bool {
    match expr {
        Expr::Name(_) => true,
        Expr::NumberLiteral(number) => matches!(number.value, Number::Int(_)),
        Expr::UnaryOp(unary) => unary.op == UnaryOp::USub && is_plain_key(&unary.operand),
        _ => false,
    }
}

fn is_container_display(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Dict(_) | Expr::DictComp(_) | Expr::List(_) | Expr::Set(_)
    )
}

/// Returns `true` for a mask, or a name to which its scope assigns only masks.
fn holds_mask<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    is_mask(expr) || checker.all_assignments_match(expr, is_mask)
}
