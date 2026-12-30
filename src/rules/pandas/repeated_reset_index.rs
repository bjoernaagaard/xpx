use ruff_diagnostics::Fix;
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::helpers::{is_const_true, is_docstring_stmt};
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{Arguments, Expr, Stmt, StmtFunctionDef};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    is_name, last_argument_range, lists_every_argument, method_call, method_without_arguments,
    range_without_decorators, replacement, single_index, value_range,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/repeated-reset-index",
    name: "repeated-reset-index",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Keep the keys as columns instead of calling `reset_index` again and again.",
};

/// The number of calls from which a function is reported.
const MANY: usize = 3;

/// Check a function that calls `reset_index` three times or more.
pub fn check<'a>(checker: &mut Checker<'a>, function: &'a StmtFunctionDef) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let resets = Resets::in_function(function);
    // The innermost function with enough calls gets the report.
    if resets.calls < MANY || resets.has_reported_function || resets.are_separate_results() {
        return;
    }
    let fix = keys_as_columns(checker, function);
    checker.report_full(
        &RULE,
        RULE.severity,
        range_without_decorators(checker, function),
        "This function calls reset_index three times or more. Keep the keys as columns from the \
         start, with groupby(keys, as_index=False), merge, and ignore_index=True, so that no index \
         has to be reset.",
        fix,
    );
}

/// The calls of `reset_index` in a function.
#[derive(Default)]
struct Resets {
    /// All calls, also those in nested functions.
    calls: usize,
    /// The calls in nested functions.
    nested_calls: usize,
    /// The calls in `return a.reset_index(), b.reset_index()`.
    returned_calls: usize,
    returns_separate_results: bool,
    has_reported_function: bool,
}

impl Resets {
    fn in_function(function: &StmtFunctionDef) -> Self {
        let mut resets = Self::default();
        resets.visit_parameters(&function.parameters);
        resets.visit_body(&function.body);
        resets
    }

    fn in_expr(expr: &Expr) -> usize {
        let mut resets = Self::default();
        resets.visit_expr(expr);
        resets.calls
    }

    /// Returns `true` if the function itself resets an index only in tuples that it returns, at
    /// most once for each value.
    fn are_separate_results(&self) -> bool {
        self.returns_separate_results && self.calls == self.nested_calls + self.returned_calls
    }
}

impl<'a> Visitor<'a> for Resets {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(function) => {
                let nested = Self::in_function(function);
                self.calls += nested.calls;
                self.nested_calls += nested.calls;
                self.has_reported_function |= nested.calls >= MANY;
            }
            Stmt::Return(result) => {
                let before = self.calls;
                visitor::walk_stmt(self, stmt);
                if let Some(Expr::Tuple(results)) = result.value.as_deref()
                    && results.iter().all(|result| Self::in_expr(result) < 2)
                {
                    self.returns_separate_results = true;
                    self.returned_calls += self.calls - before;
                }
            }
            _ => visitor::walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if method_call(expr).is_some_and(|(attr, _)| attr.attr.as_str() == "reset_index") {
            self.calls += 1;
        }
        visitor::walk_expr(self, expr);
    }
}

/// Replace a body that joins the keys of a groupby and one reduction by position:
///
/// ```python
/// group = rows.groupby(KEY, sort=False)
/// keys = group.size().reset_index()[KEY]
/// labels = group[LABELS].first().reset_index(drop=True)
/// return keys.join(labels).reset_index(drop=True)
/// ```
fn keys_as_columns(checker: &Checker<'_>, function: &StmtFunctionDef) -> Option<Fix> {
    let body = match function.body.split_first() {
        Some((first, rest)) if is_docstring_stmt(first) => rest,
        _ => &function.body,
    };
    let [first, second, third, last @ Stmt::Return(result)] = body else {
        return None;
    };
    let (group, grouped) = assignment(first)?;
    let (keys, key_columns) = assignment(second)?;
    let (labels, reduced) = assignment(third)?;

    let (groupby, by) = method_call(grouped)?;
    let [key] = by.args.as_ref() else {
        return None;
    };
    let (sizes, selected) = single_index(key_columns)?;
    let (size, "size") = method_without_arguments(reset_receiver(sizes, false)?)? else {
        return None;
    };
    let (selection, reduction) = method_without_arguments(reset_receiver(reduced, true)?)?;
    let (source, columns) = single_index(selection)?;
    let (join, joined) = method_call(reset_receiver(result.value.as_deref()?, true)?)?;
    let ([other], []) = (joined.args.as_ref(), joined.keywords.as_ref()) else {
        return None;
    };

    let is_known_shape = groupby.attr.as_str() == "groupby"
        && lists_every_argument(by)
        && by.find_keyword("as_index").is_none()
        && selects_key(selected, key)
        && is_name(size, group)
        && is_name(source, group)
        && is_group_reduction(reduction)
        && join.attr.as_str() == "join"
        && is_name(&join.value, keys)
        && is_name(other, labels)
        && group != keys
        && group != labels
        && keys != labels;
    if !is_known_shape {
        return None;
    }
    let arguments = TextRange::new(by.start(), last_argument_range(checker, by)?.end());
    let text = format!(
        "return {}.groupby{}, as_index=False)[{}].{reduction}()",
        checker.slice(value_range(checker, groupby)),
        checker.slice(arguments),
        checker.slice(columns)
    );
    replacement(checker, TextRange::new(first.start(), last.end()), text)
}

/// Split `name = value`.
fn assignment(statement: &Stmt) -> Option<(&str, &Expr)> {
    let assign = statement.as_assign_stmt()?;
    let [Expr::Name(name)] = assign.targets.as_slice() else {
        return None;
    };
    Some((name.id.as_str(), &assign.value))
}

/// `frame` in `frame.reset_index()` or, with `drops_index`, `frame.reset_index(drop=True)`.
fn reset_receiver(expr: &Expr, drops_index: bool) -> Option<&Expr> {
    let (reset, arguments) = method_call(expr)?;
    (reset.attr.as_str() == "reset_index" && drops(arguments)? == drops_index)
        .then_some(reset.value.as_ref())
}

/// Whether `reset_index` drops the index, or `None` with an option that this does not know.
fn drops(arguments: &Arguments) -> Option<bool> {
    match (arguments.args.as_ref(), arguments.keywords.as_ref()) {
        ([], []) => Some(false),
        ([], [drop]) if drop.arg.as_deref() == Some("drop") && is_const_true(&drop.value) => {
            Some(true)
        }
        _ => None,
    }
}

/// Returns `true` if `selected` is the key of the groupby, or a list of that one key.
fn selects_key(selected: &Expr, key: &Expr) -> bool {
    let is_key = |expr: &Expr| ComparableExpr::from(expr) == ComparableExpr::from(key);
    is_key(selected)
        || matches!(
            selected,
            Expr::List(list) if matches!(list.elts.as_slice(), [only] if is_key(only))
        )
}

fn is_group_reduction(method: &str) -> bool {
    matches!(
        method,
        "first" | "last" | "min" | "max" | "sum" | "mean" | "median" | "count"
    )
}
