use ruff_diagnostics::Fix;
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
use ruff_python_ast::{
    AnyNodeRef, Arguments, Comprehension, Expr, ExprAttribute, FString, Stmt, StmtAssign, StmtFor,
};
use ruff_python_semantic::analyze::typing;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Loop, comprehension_clause, is_dict_name, is_name, is_repeatable_receiver, iterable_source,
    mentions_name, method_call, range_in_parent, replacement, single_index,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/column-loop",
    name: "column-loop",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Select the columns together instead of handling one column per pass of a loop.",
};

/// Check a `for` statement or a comprehension.
pub fn check<'a>(checker: &mut Checker<'a>, pass: Loop<'a>) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(message) = reduced_column(checker, pass)
        .or_else(|| built_name(checker, pass))
        .or_else(|| transformed_column(checker, pass))
    else {
        return;
    };
    let fix = match pass {
        Loop::For(statement) => columns_at_once(checker, statement),
        Loop::Comprehension(expr, clauses) => reduced_at_once(checker, expr, clauses),
    };
    checker.report_full(&RULE, RULE.severity, pass.range(), message, fix);
}

/// Methods that give one value per column.
fn is_reduction(method: &str) -> bool {
    matches!(
        method,
        "mean"
            | "median"
            | "sum"
            | "std"
            | "var"
            | "min"
            | "max"
            | "count"
            | "nunique"
            | "any"
            | "all"
    )
}

/// Methods that give a new column.
fn is_transform(method: &str) -> bool {
    matches!(
        method,
        "shift"
            | "diff"
            | "pct_change"
            | "clip"
            | "rank"
            | "cumsum"
            | "cumprod"
            | "cummax"
            | "cummin"
            | "round"
            | "interpolate"
            | "ffill"
            | "bfill"
    )
}

/// The target names that can hold a column. `range` gives positions.
fn column_names<'a>(checker: &Checker<'a>, pass: Loop<'a>) -> Vec<&'a str> {
    pass.names()
        .filter(|(_, iterable)| {
            !matches!(
                iterable,
                Expr::Call(call) if checker.semantic().match_builtin_expr(&call.func, "range")
            )
        })
        .map(|(name, _)| name)
        .collect()
}

/// The frame in `frame[column]`, unless the file shows that it is a dict.
fn frame_of<'b>(checker: &Checker<'_>, expr: &'b Expr, column: &str) -> Option<&'b Expr> {
    single_index(expr)
        .filter(|(frame, index)| is_name(index, column) && !is_dict_name(checker, frame))
        .map(|(frame, _)| frame)
}

/// `df[name].mean()`, `(df[name] - x).abs()` or `df[name] - df["base"]`.
fn reduced_column<'a>(checker: &Checker<'a>, pass: Loop<'a>) -> Option<String> {
    let mut frame = None;
    column_names(checker, pass).into_iter().find(|column| {
        pass.any(|expr| {
            frame = reduced_frame(checker, expr, column);
            frame.is_some()
        })
    })?;
    let frame = frame?;
    Some(format!(
        "This reduces one column of {frame} per pass. Select the columns at once and reduce them in \
         one call, as in {frame}[names].sub({frame}[\"base\"], axis=0).abs().mean(), which returns \
         one value per column."
    ))
}

fn reduced_frame<'a>(checker: &Checker<'a>, expr: &Expr, column: &str) -> Option<&'a str> {
    if let Expr::BinOp(binary) = expr {
        return [(&binary.left, &binary.right), (&binary.right, &binary.left)]
            .into_iter()
            .find_map(|(one, other)| {
                let frame = frame_of(checker, one, column)?;
                let (other_frame, label) = single_index(other)?;
                (matches!(label, Expr::StringLiteral(_) | Expr::FString(_))
                    && ComparableExpr::from(frame) == ComparableExpr::from(other_frame))
                .then(|| checker.slice(frame))
            });
    }
    let (attr, _) = method_call(expr)?;
    let method = attr.attr.as_str();
    if !is_reduction(method) && !matches!(method, "abs" | "isna" | "fillna") {
        return None;
    }
    let mut frame = None;
    any_over_expr(&attr.value, |inner| {
        frame = frame_of(checker, inner, column).map(|frame| checker.slice(frame));
        frame.is_some()
    });
    frame
}

/// `df[f"{name} Volume"].fillna(0)` in a `for` statement.
fn built_name<'a>(checker: &Checker<'a>, pass: Loop<'a>) -> Option<String> {
    let Loop::For(statement) = pass else {
        return None;
    };
    let mut found = None;
    pass.any(|expr| {
        found = method_call(expr).and_then(|(attr, _)| {
            let (frame, label) = single_index(&attr.value)?;
            let name = built_from(label, |name| mentions_name(&statement.target, name))?;
            (!is_dict_name(checker, frame)).then(|| (checker.slice(frame), name.to_string()))
        });
        found.is_some()
    });
    let (frame, name) = found?;
    Some(format!(
        "This handles one column of {frame} per pass, with a name built from {name}. Build the list \
         of names once and select the columns together, as in {frame}[names].fillna(0.0)."
    ))
}

/// The name in a placeholder of an f-string that `is_wanted` accepts.
fn built_from(label: &Expr, is_wanted: impl Fn(&str) -> bool) -> Option<&str> {
    label
        .as_f_string_expr()?
        .value
        .f_strings()
        .flat_map(|part: &FString| part.elements.interpolations())
        .filter_map(|placeholder| placeholder.expression.as_name_expr())
        .map(|name| name.id.as_str())
        .find(|name| is_wanted(name))
}

/// `df[...] = df[name].shift(1)` in a `for` statement.
fn transformed_column<'a>(checker: &Checker<'a>, pass: Loop<'a>) -> Option<String> {
    let Loop::For(statement) = pass else {
        return None;
    };
    let columns = column_names(checker, pass);
    let mut assignments = Assignments::default();
    assignments.visit_body(&statement.body);
    let (frame, method) = assignments.found.into_iter().find_map(|assign| {
        let [Expr::Subscript(target)] = assign.targets.as_slice() else {
            return None;
        };
        let (attr, _) = method_call(&assign.value)?;
        let frame = columns
            .iter()
            .find_map(|column| frame_of(checker, &attr.value, column))?;
        (is_transform(attr.attr.as_str())
            && ComparableExpr::from(frame) == ComparableExpr::from(target.value.as_ref()))
        .then(|| (checker.slice(frame), attr.attr.as_str()))
    })?;
    Some(format!(
        "This applies .{method} to one column of {frame} per pass. Select the columns at once and \
         transform them in one call, as in {frame}[names].{method}(...), and join new columns with \
         .add_suffix(\"_lag1\") or pd.concat."
    ))
}

#[derive(Default)]
struct Assignments<'a> {
    found: Vec<&'a StmtAssign>,
}

impl<'a> StatementVisitor<'a> for Assignments<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if let Stmt::Assign(assign) = stmt {
            self.found.push(assign);
        }
        walk_stmt(self, stmt);
    }
}

/// `for c in cols: df[f"{c}_lag1"] = df[c].shift(1)` ->
/// `df[[f"{c}_lag1" for c in cols]] = df[cols].shift(1)`.
///
/// This writes to the same frame as the loop. A `join` would bind a new one, which a caller that
/// passed the frame does not see.
fn columns_at_once<'a>(checker: &Checker<'a>, statement: &'a StmtFor) -> Option<Fix> {
    let ([Stmt::Assign(assign)], Expr::Name(column)) =
        (statement.body.as_slice(), statement.target.as_ref())
    else {
        return None;
    };
    let [target] = assign.targets.as_slice() else {
        return None;
    };
    let column = column.id.as_str();
    let (attr, arguments) = method_call(&assign.value)?;
    let method = attr.attr.as_str();
    let works_on_frames =
        is_transform(method) || matches!(method, "fillna" | "abs" | "isna" | "astype");
    if !works_on_frames
        || !has_literals_only(arguments)
        || !is_repeatable(&statement.iter)
        || is_single_use_iterator(checker, &statement.iter)
    {
        return None;
    }
    let clause = comprehension_clause(checker, statement)?;
    let columns = |expr: &Expr| {
        let (frame, label) = single_index(expr)?;
        if !is_repeatable_receiver(frame) || mentions_name(frame, column) {
            return None;
        }
        let labels = if is_name(label, column) {
            list_source(checker, &statement.iter, statement)
        } else {
            built_from(label, |name| name == column)?;
            format!("[{} {clause}]", checker.slice(label))
        };
        let frame = checker.slice(range_in_parent(checker, frame, expr.into()));
        Some(format!("{frame}[{labels}]"))
    };
    let text = format!(
        "{} = {}.{method}{}",
        columns(target)?,
        columns(&attr.value)?,
        checker.slice(arguments)
    );
    replacement(checker, statement.range(), text)
}

/// `{c: df[c].mean() for c in cols}` -> `df[cols].mean().to_dict()`, and a list to `.tolist()`.
fn reduced_at_once(checker: &Checker<'_>, expr: &Expr, clauses: &[Comprehension]) -> Option<Fix> {
    let [clause] = clauses else {
        return None;
    };
    let column = clause.target.as_name_expr()?.id.as_str();
    let (value, conversion) = match expr {
        Expr::ListComp(list) => (&list.elt, "tolist"),
        Expr::DictComp(dict) if dict.key.as_ref().is_some_and(|key| is_name(key, column)) => {
            (&dict.value, "to_dict")
        }
        _ => return None,
    };
    let (ExprAttribute { attr, value, .. }, arguments) = method_call(value)?;
    let (frame, label) = single_index(value)?;
    if !is_reduction(attr.as_str())
        || !arguments.is_empty()
        || !clause.ifs.is_empty()
        || clause.is_async
        || !is_name(label, column)
        || mentions_name(frame, column)
        || !is_repeatable_receiver(frame)
    {
        return None;
    }
    let frame = checker.slice(range_in_parent(checker, frame, value.as_ref().into()));
    let columns = list_source(checker, &clause.iter, clause);
    replacement(
        checker,
        expr.range(),
        format!("{frame}[{columns}].{attr}().{conversion}()"),
    )
}

/// Returns `true` if every argument is a literal, which means the same for a column and a frame.
fn has_literals_only(arguments: &Arguments) -> bool {
    arguments.iter_source_order().all(|argument| {
        let value = match argument.value() {
            Expr::UnaryOp(unary) => &unary.operand,
            value => value,
        };
        value.is_literal_expr()
    }) && arguments
        .keywords
        .iter()
        .all(|keyword| keyword.arg.is_some())
}

fn is_repeatable(iterable: &Expr) -> bool {
    match iterable {
        Expr::List(list) => list.elts.iter().all(is_repeatable_receiver),
        _ => is_repeatable_receiver(iterable),
    }
}

/// Returns `true` when `iterable` is known to be a single-use iterator (which cannot be iterated
/// twice across the target and value of `columns_at_once`).
fn is_single_use_iterator<'a>(checker: &Checker<'a>, iterable: &'a Expr) -> bool {
    let is_iter_expr = |expr: &'a Expr| match expr {
        Expr::Generator(_) => true,
        Expr::Call(call) => {
            matches!(
                checker.semantic().resolve_builtin_symbol(&call.func),
                Some("iter" | "map" | "filter" | "zip" | "enumerate" | "reversed")
            ) || checker.resolves_unambiguously_to_module(&call.func, "itertools")
        }
        _ => false,
    };
    is_iter_expr(iterable) || checker.all_assignments_match(iterable, is_iter_expr)
}

/// Source of the names as a list, because a frame reads a tuple as one label.
fn list_source<'a>(
    checker: &Checker<'_>,
    iterable: &Expr,
    parent: impl Into<AnyNodeRef<'a>>,
) -> String {
    let semantic = checker.semantic();
    let source = iterable_source(checker, iterable, parent.into());
    let is_list = match iterable {
        Expr::List(_) | Expr::ListComp(_) => true,
        Expr::Name(name) => semantic
            .only_binding(name)
            .is_some_and(|id| typing::is_list(semantic.binding(id), semantic)),
        _ => false,
    };
    if is_list {
        source
    } else {
        format!("list({source})")
    }
}
