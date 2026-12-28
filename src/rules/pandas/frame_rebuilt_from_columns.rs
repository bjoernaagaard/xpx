use std::fmt::Write as _;

use ruff_diagnostics::Fix;
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{Expr, ExprCall, ExprDict, ExprStringLiteral, Stmt};
use ruff_python_trivia::indentation_at_offset;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    binds_or_suspends, is_dict_name, is_identifier, is_name, is_pandas_function,
    is_repeatable_receiver, mentions_name, replacement, single_index, substitute,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/frame-rebuilt-from-columns",
    name: "frame-rebuilt-from-columns",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Rename and select columns instead of building a frame from them one at a time.",
};

/// Check `pd.DataFrame({"a": raw["A"], "b": raw["B"], "c": raw["C"]})`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(Expr::Dict(columns)) = call.arguments.args.first() else {
        return;
    };
    if columns.len() < 3 || !is_pandas_function(checker, &call.func, "DataFrame") {
        return;
    }
    let Some(frame) = source_frame(checker, columns) else {
        return;
    };
    let fix = rename_and_select(checker, call, columns, frame);
    let message = format!(
        "This builds a frame from the columns of {frame} one at a time. Use \
         {frame}.rename(columns=names)[list(names.values())], and convert the columns that change \
         with assign or in the call that reads the file.",
        frame = checker.slice(frame)
    );
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

/// The first frame that three or more values take a column from.
fn source_frame<'a>(checker: &Checker<'a>, columns: &'a ExprDict) -> Option<&'a Expr> {
    let mut counts: Vec<(ComparableExpr<'a>, &'a Expr, usize)> = Vec::new();
    for item in columns.iter().filter(|item| item.key.is_some()) {
        let mut sources = ColumnSources::default();
        sources.visit_expr(&item.value);
        let mut seen: Vec<ComparableExpr<'a>> = Vec::new();
        for source in sources.0 {
            let comparable = ComparableExpr::from(source);
            if seen.contains(&comparable) {
                continue;
            }
            match counts.iter_mut().find(|(found, ..)| *found == comparable) {
                Some((.., count)) => *count += 1,
                None => counts.push((ComparableExpr::from(source), source, 1)),
            }
            seen.push(comparable);
        }
    }
    counts
        .into_iter()
        .find(|(_, source, count)| *count >= 3 && !is_dict_name(checker, source))
        .map(|(_, source, _)| source)
}

/// Every `raw` in `raw["A"]` or `raw[name]`. A number or a slice takes rows, or items of an array.
#[derive(Default)]
struct ColumnSources<'a>(Vec<&'a Expr>);

impl<'a> Visitor<'a> for ColumnSources<'a> {
    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Some((source, label)) = single_index(expr)
            && !matches!(
                label,
                Expr::NumberLiteral(_) | Expr::UnaryOp(_) | Expr::Slice(_)
            )
        {
            self.0.push(source);
        }
        visitor::walk_expr(self, expr);
    }
}

/// Write a dict of the names, the renamed selection, and an `assign` for the changed columns.
///
/// Each value must use one column of `frame`, under its own name.
fn rename_and_select<'a>(
    checker: &Checker<'a>,
    call: &'a ExprCall,
    columns: &'a ExprDict,
    frame: &'a Expr,
) -> Option<Fix> {
    let semantic = checker.semantic();
    let scope = &semantic.current_scope().kind;
    let statement = semantic.current_statement();
    let (target, value) = match statement {
        Stmt::Assign(assign) => match assign.targets.as_slice() {
            [Expr::Name(target)] => (Some(target.id.as_str()), assign.value.as_ref()),
            _ => return None,
        },
        Stmt::Return(statement) => (None, statement.value.as_deref()?),
        _ => return None,
    };
    let (names, blank_line) = if scope.is_module() {
        ("NAMES", checker.stylist().line_ending().as_str())
    } else {
        ("names", "")
    };
    if value.range() != call.range()
        || call.arguments.len() != 1
        || scope.is_class()
        || !is_repeatable_receiver(frame)
        || !semantic.is_available(names)
        || !semantic.has_builtin_binding("list")
    {
        return None;
    }

    let mut renamed: Vec<(&str, &str)> = Vec::with_capacity(columns.len());
    let mut pairs = String::new();
    let mut assigned = String::new();
    for item in columns {
        let new = item.key.as_ref()?.as_string_literal_expr()?;
        let old = only_column(&item.value, frame)?;
        let (old_name, new_name) = (old.value.to_str(), new.value.to_str());
        if renamed
            .iter()
            .any(|(old, new)| *old == old_name || *new == new_name)
        {
            return None;
        }
        renamed.push((old_name, new_name));
        let separator = if pairs.is_empty() { "" } else { ", " };
        write!(
            pairs,
            "{separator}{}: {}",
            checker.slice(old),
            checker.slice(new)
        )
        .ok()?;
        if column_of(&item.value, frame).is_none() {
            let changed = changed_column(checker, &item.value, frame, target?, new)?;
            let separator = if assigned.is_empty() { "" } else { ", " };
            write!(assigned, "{separator}{new_name}={changed}").ok()?;
        }
    }

    let newline = checker.stylist().line_ending().as_str();
    let indentation = indentation_at_offset(statement.start(), checker.source())?;
    let result = target.map_or_else(|| "return ".to_string(), |target| format!("{target} = "));
    let mut text = format!(
        "{names} = {{{pairs}}}{newline}{blank_line}{indentation}{result}{}.rename(columns={names})\
         [list({names}.values())]",
        checker.slice(frame)
    );
    if let Some(target) = target
        && !assigned.is_empty()
    {
        write!(
            text,
            "{newline}{indentation}{target} = {target}.assign({assigned})"
        )
        .ok()?;
    }
    replacement(checker, statement.range(), text)
}

/// `"A"` in `raw["A"]`.
fn column_of<'a>(expr: &'a Expr, frame: &Expr) -> Option<&'a ExprStringLiteral> {
    let (source, label) = single_index(expr)?;
    (ComparableExpr::from(source) == ComparableExpr::from(frame))
        .then(|| label.as_string_literal_expr())
        .flatten()
}

/// The column that `value` takes from `frame`, when it takes one and has no other use of `frame`.
fn only_column<'a>(value: &'a Expr, frame: &Expr) -> Option<&'a ExprStringLiteral> {
    let mut found = Columns {
        frame,
        labels: Vec::new(),
        has_other_use: false,
    };
    found.visit_expr(value);
    let (first, rest) = found.labels.split_first()?;
    (!found.has_other_use
        && rest
            .iter()
            .all(|label| label.value.to_str() == first.value.to_str()))
    .then_some(*first)
}

struct Columns<'a, 'f> {
    frame: &'f Expr,
    labels: Vec<&'a ExprStringLiteral>,
    has_other_use: bool,
}

impl<'a> Visitor<'a> for Columns<'a, '_> {
    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Some(label) = column_of(expr, self.frame) {
            self.labels.push(label);
        } else if ComparableExpr::from(expr) == ComparableExpr::from(self.frame) {
            self.has_other_use = true;
        } else {
            visitor::walk_expr(self, expr);
        }
    }
}

/// Source of `value` with the column `new` of the renamed frame, for `target.assign(new=...)`.
fn changed_column<'a>(
    checker: &Checker<'a>,
    value: &'a Expr,
    frame: &Expr,
    target: &str,
    new: &ExprStringLiteral,
) -> Option<String> {
    // The quotes of the new name can clash with those of an f-string.
    if !is_identifier(new.value.to_str())
        || (!is_name(frame, target) && mentions_name(value, target))
        || any_over_expr(value, Expr::is_f_string_expr)
        || binds_or_suspends(value)
    {
        return None;
    }
    let column = format!("{target}[{}]", checker.slice(new));
    let (text, _) = substitute(checker, value, |expr| {
        column_of(expr, frame).map(|_| column.clone())
    });
    Some(text)
}
