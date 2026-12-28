use std::path::{Component, Path};

use ruff_diagnostics::Fix;
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::{Expr, StmtFor};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Loop, collecting_loop, is_arithmetic, is_name, is_repeatable_receiver, replacement,
    single_index, substitute,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/index-loop",
    name: "index-loop",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Compute on whole columns instead of reading a frame one index label at a time.",
};

/// Check a `for` statement or a comprehension.
pub fn check<'a>(checker: &mut Checker<'a>, pass: Loop<'a>) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let reads_by_label = pass.names().any(|(label, iterable)| {
        indexed_frame(iterable).is_some_and(|frame| {
            let read = LabelRead { frame, label };
            pass.any(|expr| read.matches(expr))
        })
    });
    if !reads_by_label || is_test_path(checker.path()) {
        return;
    }
    let fix = match pass {
        Loop::For(statement) => collected_column(checker, statement),
        Loop::Comprehension(expr, _) => listed_column(checker, expr),
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        pass.range(),
        "A loop over index labels runs Python once per row. Compute on whole columns instead, such \
         as df[\"a\"] * df[\"w\"].",
        fix,
    );
}

/// Test files, `conftest.py` and everything below a `tests` folder.
fn is_test_path(path: &Path) -> bool {
    let in_tests = path
        .components()
        .any(|component| matches!(component, Component::Normal(name) if name == "tests"));
    in_tests
        || path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".py"))
            .is_some_and(|stem| {
                stem == "conftest" || stem.starts_with("test_") || stem.ends_with("_test")
            })
}

/// `df` in `df.index`.
fn indexed_frame(iterable: &Expr) -> Option<&Expr> {
    let Expr::Attribute(attr) = iterable else {
        return None;
    };
    (attr.attr.as_str() == "index").then_some(attr.value.as_ref())
}

/// The frame and the loop variable of a loop over `frame.index`.
#[derive(Clone, Copy)]
struct LabelRead<'a> {
    frame: &'a Expr,
    label: &'a str,
}

impl LabelRead<'_> {
    fn is_frame(self, expr: &Expr) -> bool {
        ComparableExpr::from(expr) == ComparableExpr::from(self.frame)
    }

    /// `df.loc[label]`, `df.loc[label, "a"]`, `df.at[label, "a"]` or `df["a"][label]`.
    fn matches(self, expr: &Expr) -> bool {
        let Expr::Subscript(subscript) = expr else {
            return false;
        };
        let is_whole_row = matches!(
            subscript.value.as_ref(),
            Expr::Attribute(attr) if attr.attr.as_str() == "loc" && self.is_frame(&attr.value)
        ) && is_name(&subscript.slice, self.label);
        is_whole_row || self.column(expr).is_some()
    }

    /// `"a"` in `df.loc[label, "a"]`, `df.at[label, "a"]` or `df["a"][label]`.
    fn column(self, expr: &Expr) -> Option<&Expr> {
        let Expr::Subscript(subscript) = expr else {
            return None;
        };
        match (subscript.value.as_ref(), subscript.slice.as_ref()) {
            (Expr::Attribute(attr), Expr::Tuple(indexes)) => {
                let [label, column, ..] = indexes.elts.as_slice() else {
                    return None;
                };
                (matches!(attr.attr.as_str(), "loc" | "at")
                    && !indexes.parenthesized
                    && self.is_frame(&attr.value)
                    && is_name(label, self.label))
                .then_some(column)
            }
            (value, label) if is_name(label, self.label) => {
                let (frame, column) = single_index(value)?;
                self.is_frame(frame).then_some(column)
            }
            _ => None,
        }
    }

    /// Source of `value` on whole columns as a list, when it is arithmetic on columns that have a
    /// text label.
    fn on_columns<'a>(self, checker: &Checker<'a>, value: &'a Expr) -> Option<String> {
        let text_column = |expr: &Expr| {
            self.column(expr)
                .filter(|column| column.is_string_literal_expr() && has_two_indexes_at_most(expr))
                .map(Ranged::range)
        };
        if !is_repeatable_receiver(self.frame)
            || !is_arithmetic(value, &|expr| text_column(expr).is_some())
        {
            return None;
        }
        let frame = checker.slice(self.frame);
        let (text, reads) = substitute(checker, value, |expr| {
            text_column(expr).map(|column| format!("{frame}[{}]", checker.slice(column)))
        });
        match (reads, value) {
            (0, _) => None,
            (_, Expr::Subscript(_)) => Some(format!("{text}.tolist()")),
            _ => Some(format!("({text}).tolist()")),
        }
    }
}

fn has_two_indexes_at_most(expr: &Expr) -> bool {
    !matches!(
        expr,
        Expr::Subscript(subscript)
            if matches!(subscript.slice.as_ref(), Expr::Tuple(indexes) if indexes.len() > 2)
    )
}

/// `out = []` and a loop that only appends -> `out = (df["a"] * df["w"]).tolist()`.
fn collected_column<'a>(checker: &Checker<'a>, statement: &'a StmtFor) -> Option<Fix> {
    let collected = collecting_loop(checker, statement)?;
    let read = LabelRead {
        frame: indexed_frame(&statement.iter)?,
        label: statement.target.as_name_expr()?.id.as_str(),
    };
    let text = read.on_columns(checker, collected.value)?;
    replacement(
        checker,
        TextRange::new(collected.empty.start(), statement.end()),
        text,
    )
}

/// `[df.loc[label, "a"] * 2 for label in df.index]` -> `(df["a"] * 2).tolist()`.
fn listed_column<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<Fix> {
    let list = expr.as_list_comp_expr()?;
    let [clause] = list.generators.as_slice() else {
        return None;
    };
    if clause.is_async || !clause.ifs.is_empty() {
        return None;
    }
    let read = LabelRead {
        frame: indexed_frame(&clause.iter)?,
        label: clause.target.as_name_expr()?.id.as_str(),
    };
    let text = read.on_columns(checker, &list.elt)?;
    replacement(checker, expr.range(), text)
}
