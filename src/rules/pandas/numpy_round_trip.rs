use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{
    Expr, ExprCall, ExprContext, ExprName, ExprSubscript, Stmt, StmtFunctionDef,
};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    grouping_method, has_comment, is_arithmetic, is_dict_name, is_name, is_string_subscript,
    method_call, method_suffix_range,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/numpy-round-trip",
    name: "numpy-round-trip",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Compute on columns instead of arrays that go back into the frame.",
};

/// Check a function that calls `to_numpy` three times or more and assigns to a column.
pub fn check<'a>(checker: &mut Checker<'a>, function: &'a StmtFunctionDef) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let mut scan = Scan::default();
    scan.visit_parameters(&function.parameters);
    scan.visit_body(&function.body);
    scan.writes
        .retain(|(target, _)| !is_dict_name(checker, &target.value));
    if scan.arrays.len() < 3 || scan.writes.is_empty() {
        return;
    }
    let fix = on_columns(checker, function, &scan);
    checker.report_full(
        &RULE,
        RULE.severity,
        range_without_decorators(checker, function),
        "This function takes columns out with to_numpy three times or more and writes arrays back \
         into a frame. Compute on the columns in pandas, or take the arrays out once and return \
         arrays, so that the row order is not kept by hand.",
        fix,
    );
}

fn range_without_decorators(checker: &Checker<'_>, function: &StmtFunctionDef) -> TextRange {
    let Some(decorator) = function.decorator_list.last() else {
        return function.range();
    };
    let header = TextRange::new(decorator.end(), function.name.start());
    let start = checker
        .tokens()
        .in_range(header)
        .iter()
        .find(|token| matches!(token.kind(), TokenKind::Def | TokenKind::Async))
        .map_or(function.start(), Ranged::start);
    TextRange::new(start, function.end())
}

#[derive(Default)]
struct Scan<'a> {
    /// Each `x.to_numpy()`.
    arrays: Vec<&'a ExprCall>,
    /// Each `name = value`.
    variables: Vec<(&'a str, &'a Expr)>,
    /// Each `frame["a"] = value`.
    writes: Vec<(&'a ExprSubscript, &'a Expr)>,
    names: Vec<&'a ExprName>,
}

impl<'a> Scan<'a> {
    fn add_assignment(&mut self, target: &'a Expr, value: &'a Expr) {
        match target {
            Expr::Name(name) => self.variables.push((name.id.as_str(), value)),
            Expr::Subscript(subscript)
                if matches!(
                    subscript.slice.as_ref(),
                    Expr::StringLiteral(_) | Expr::FString(_)
                ) =>
            {
                self.writes.push((subscript, value));
            }
            _ => {}
        }
    }

    fn times_bound(&self, name: &str) -> usize {
        self.names
            .iter()
            .filter(|found| found.id.as_str() == name && !matches!(found.ctx, ExprContext::Load))
            .count()
    }
}

impl<'a> Visitor<'a> for Scan<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::Assign(assign) => {
                for target in &assign.targets {
                    self.add_assignment(target, &assign.value);
                }
            }
            Stmt::AnnAssign(assign) => {
                if let Some(value) = &assign.value {
                    self.add_assignment(&assign.target, value);
                }
            }
            _ => {}
        }
        visitor::walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Call(call) if is_to_numpy(call) => self.arrays.push(call),
            Expr::Name(name) => self.names.push(name),
            _ => {}
        }
        visitor::walk_expr(self, expr);
    }
}

fn is_to_numpy(call: &ExprCall) -> bool {
    matches!(call.func.as_ref(), Expr::Attribute(attr) if attr.attr.as_str() == "to_numpy")
}

/// Drop each `.to_numpy()`, so that the arithmetic runs on the columns.
///
/// This needs every array to be a variable that holds a column of the one frame that the function
/// writes to, and to be read only in arithmetic for a column of that frame. The columns then have
/// the same index, and each row meets the same row as before.
fn on_columns(checker: &Checker<'_>, function: &StmtFunctionDef, scan: &Scan<'_>) -> Option<Fix> {
    let frame = scan.writes.first()?.0.value.as_name_expr()?.id.as_str();
    let is_parameter = function
        .parameters
        .iter()
        .any(|parameter| parameter.name().as_str() == frame);
    if usize::from(is_parameter) + scan.times_bound(frame) != 1
        || !scan
            .writes
            .iter()
            .all(|(target, _)| is_name(&target.value, frame))
    {
        return None;
    }

    let mut edits = Vec::with_capacity(scan.arrays.len());
    let mut arrays = Vec::with_capacity(scan.arrays.len());
    for call in &scan.arrays {
        let (name, _) = scan
            .variables
            .iter()
            .find(|(_, value)| value.range() == call.range())?;
        let column = &call.func.as_attribute_expr()?.value;
        let suffix = method_suffix_range(checker, call)?;
        if scan.times_bound(name) != 1
            || !call.arguments.is_empty()
            || !is_column_of(column, frame)
            || has_comment(checker, suffix)
        {
            return None;
        }
        arrays.push(*name);
        edits.push(Edit::range_deletion(suffix));
    }

    let is_operand = |expr: &Expr| match expr {
        Expr::Name(name) => arrays.contains(&name.id.as_str()),
        _ => is_column_of(expr, frame),
    };
    let is_used_in_arithmetic = scan
        .names
        .iter()
        .filter(|name| matches!(name.ctx, ExprContext::Load) && arrays.contains(&name.id.as_str()))
        .all(|name| {
            scan.writes.iter().any(|(_, value)| {
                value.range().contains_range(name.range()) && is_arithmetic(value, &is_operand)
            })
        });
    let mut edits = edits.into_iter();
    is_used_in_arithmetic.then(|| Some(Fix::unsafe_edits(edits.next()?, edits)))?
}

/// Returns `true` for `frame["a"]` and `frame.groupby("k")["a"].transform("sum")`, which have one
/// value for each row of `frame`.
fn is_column_of(expr: &Expr, frame: &str) -> bool {
    if let Expr::Subscript(subscript) = expr {
        return is_string_subscript(expr) && is_name(&subscript.value, frame);
    }
    method_call(expr).is_some_and(|(attr, _)| {
        attr.attr.as_str() == "transform"
            && grouping_method(&attr.value) == Some("groupby")
            && is_name(root(&attr.value), frame)
    })
}

/// `df` in `df.groupby("k")["a"]`.
fn root(mut expr: &Expr) -> &Expr {
    loop {
        expr = match expr {
            Expr::Attribute(attr) => &attr.value,
            Expr::Subscript(subscript) => &subscript.value,
            Expr::Call(call) => &call.func,
            _ => return expr,
        };
    }
}
