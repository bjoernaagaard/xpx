//! Repeated boolean masks in one straight-line block.
//!
//! The rule never tracks aliases. Calls other than reductions of masked rows, writes through an
//! attribute or subscript, conditional expressions and compound statements drop all previous masks.

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::statement_visitor::{StatementVisitor, walk_body, walk_stmt};
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Expr, ExprCall, ExprCompare, Operator, Stmt, StmtFunctionDef, UnaryOp};
use ruff_python_semantic::ScopeId;
use ruff_python_trivia::indentation_at_offset;
use ruff_source_file::LineRanges;
use ruff_text_size::{Ranged, TextSize};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{has_only_literals, is_value_comparison};

pub static RULE: RuleMeta = RuleMeta {
    id: "optimize/repeated-mask",
    name: "repeated-mask",
    pack: Pack::Optimize,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Bind a repeated boolean mask once and reuse it.",
};

const MESSAGE: &str = "This function computes the same boolean mask or masked slice more than once. Bind the mask once and reuse it.";

/// Names that can read or write locals by string, which makes a new local observable.
const FRAME_INSPECTION: [&str; 5] = ["locals", "vars", "dir", "eval", "exec"];

pub fn check<'a>(checker: &mut Checker<'a>, func: &'a StmtFunctionDef) {
    let mut blocks = Blocks::default();
    // The statement hook runs in the enclosing scope, before entering the function.
    if let Some(scope) = checker.scope_id_for_range(func.range()) {
        blocks.function = Some((checker, scope));
        checker.with_eval_scope(scope, || blocks.visit_body(&func.body));
    } else {
        blocks.visit_body(&func.body);
    }
    let mut repeated = blocks.repeated;
    if repeated.is_empty() {
        return;
    }
    repeated.sort_by_key(|mask| mask.first.start());
    let mut names = LocalNames::in_function(checker, func);
    for mask in &repeated {
        let fix = names
            .as_mut()
            .and_then(|names| bind_once(checker, mask, names));
        checker.report_full(&RULE, RULE.severity, mask.first.range(), MESSAGE, fix);
    }
}

/// One mask and the places that compute it with no write in between.
struct Mask<'a> {
    first: &'a Expr,
    repeats: Vec<&'a Expr>,
    /// The statement of `first`, if the mask can move before it.
    anchor: Option<&'a Stmt>,
}

/// The masks of every straight-line block in one function, without nested functions and classes.
#[derive(Default)]
struct Blocks<'checker, 'a> {
    function: Option<(&'checker Checker<'a>, ScopeId)>,
    active: FxHashMap<ComparableExpr<'a>, Mask<'a>>,
    /// Where each name was last bound since the last [`Self::forget`].
    rebound: FxHashMap<&'a str, TextSize>,
    /// The current statement, until something with a side effect runs in it.
    anchor: Option<&'a Stmt>,
    /// Inside `try` or `with`, where moving a mask could change which exception is caught.
    is_guarded: bool,
    repeated: Vec<Mask<'a>>,
}

impl<'a> StatementVisitor<'a> for Blocks<'_, 'a> {
    fn visit_body(&mut self, body: &'a [Stmt]) {
        self.forget();
        walk_body(self, body);
        self.forget();
    }

    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        self.anchor = (!self.is_guarded).then_some(stmt);
        match stmt {
            Stmt::Assign(assign) => {
                self.scan(&assign.value);
                for target in &assign.targets {
                    self.bind(target, stmt.end());
                }
            }
            Stmt::AnnAssign(assign) => {
                if let Some(value) = &assign.value {
                    self.scan(value);
                }
                self.bind(&assign.target, stmt.end());
            }
            Stmt::AugAssign(assign) if assign.target.is_name_expr() => {
                self.scan(&assign.value);
                // `+=` can write in place to an object that another name shares.
                self.forget();
            }
            Stmt::Expr(statement) => self.scan(&statement.value),
            Stmt::Return(statement) => {
                if let Some(value) = &statement.value {
                    self.scan(value);
                }
                self.forget();
            }
            Stmt::Pass(_) => {}
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => self.forget(),
            _ => {
                self.forget();
                let was_guarded = self.is_guarded;
                self.is_guarded |= matches!(stmt, Stmt::Try(_) | Stmt::With(_));
                walk_stmt(self, stmt);
                self.is_guarded = was_guarded;
            }
        }
    }
}

impl<'a> Blocks<'_, 'a> {
    fn forget(&mut self) {
        self.anchor = None;
        self.rebound.clear();
        for (_, mask) in self.active.drain() {
            if !mask.repeats.is_empty() {
                self.repeated.push(mask);
            }
        }
    }

    fn bind(&mut self, target: &'a Expr, end: TextSize) {
        if let Expr::Name(name) = target {
            self.rebound.insert(name.id.as_str(), end);
        } else {
            self.forget();
        }
    }

    /// Visit an expression in evaluation order.
    fn scan(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Name(_) => {}
            Expr::Attribute(attr) => self.scan(&attr.value),
            Expr::Subscript(subscript) => {
                self.scan(&subscript.value);
                for key in index_keys(&subscript.slice) {
                    if self.is_row_mask(&subscript.value, key) {
                        self.record(key);
                    } else {
                        self.scan(key);
                    }
                }
            }
            Expr::Slice(slice) => {
                for part in [&slice.lower, &slice.upper, &slice.step]
                    .into_iter()
                    .flatten()
                {
                    self.scan(part);
                }
            }
            Expr::BinOp(binary) => {
                self.scan(&binary.left);
                self.scan(&binary.right);
            }
            Expr::UnaryOp(unary) => self.scan(&unary.operand),
            Expr::Compare(compare) if is_elementwise(compare) => {
                for operand in &compare.operands {
                    self.scan(operand);
                }
            }
            Expr::Tuple(tuple) => tuple.elts.iter().for_each(|elt| self.scan(elt)),
            Expr::List(list) => list.elts.iter().for_each(|elt| self.scan(elt)),
            Expr::Call(call) => self.scan_call(call),
            _ if expr.is_literal_expr() => {}
            _ => self.forget(),
        }
    }

    fn is_row_mask(&self, receiver: &Expr, key: &Expr) -> bool {
        if !is_mask(key) {
            return false;
        }
        match receiver {
            // A tuple lookup picks one element. That element may itself support row selection.
            Expr::Name(name) => !self.function.is_some_and(|(checker, scope)| {
                checker.semantic().scopes[scope]
                    .get(name.id.as_str())
                    .is_some()
                    && checker.all_assignments_match(receiver, Expr::is_tuple_expr)
            }),
            Expr::Attribute(_) | Expr::Subscript(_) => true,
            _ => false,
        }
    }

    fn scan_call(&mut self, call: &'a ExprCall) {
        self.scan(&call.func);
        if is_reduction_of_masked_rows(call, self) {
            return;
        }
        // Python evaluates positional arguments before keyword arguments.
        for argument in &call.arguments.args {
            self.scan(argument);
        }
        for keyword in &call.arguments.keywords {
            self.scan(&keyword.value);
            // `**names` runs the methods of a mapping.
            if keyword.arg.is_none() {
                self.forget();
            }
        }
        self.forget();
    }

    fn record(&mut self, expr: &'a Expr) {
        let key = ComparableExpr::from(expr);
        if let Some(mask) = self.active.get_mut(&key) {
            let first = mask.first.start();
            let is_stale = any_over_expr(expr, |inner| {
                inner.as_name_expr().is_some_and(|name| {
                    self.rebound
                        .get(name.id.as_str())
                        .is_some_and(|&write| write >= first)
                })
            });
            if !is_stale {
                mask.repeats.push(expr);
                return;
            }
        }
        let mask = Mask {
            first: expr,
            repeats: Vec::new(),
            anchor: self.anchor,
        };
        if let Some(stale) = self.active.insert(key, mask)
            && !stale.repeats.is_empty()
        {
            self.repeated.push(stale);
        }
    }
}

/// `a` and `b` of `x[a, b]`, or the one key of `x[a]`.
fn index_keys(index: &Expr) -> &[Expr] {
    match index {
        Expr::Tuple(tuple) => &tuple.elts,
        _ => std::slice::from_ref(index),
    }
}

fn is_mask(expr: &Expr) -> bool {
    is_boolean(expr) && is_pure(expr)
}

/// A comparison, or `&`, `|`, `^` and `~` of comparisons. `x[(a > 0) | b]` can index with integers.
fn is_boolean(expr: &Expr) -> bool {
    match expr {
        Expr::Compare(compare) => is_elementwise(compare),
        Expr::BinOp(binary) => {
            matches!(
                binary.op,
                Operator::BitAnd | Operator::BitOr | Operator::BitXor
            ) && is_boolean(&binary.left)
                && is_boolean(&binary.right)
        }
        Expr::UnaryOp(unary) => unary.op == UnaryOp::Invert && is_boolean(&unary.operand),
        _ => false,
    }
}

/// One comparison. `a < b < c` may not read `c`, and `a in b` can consume `b`.
fn is_elementwise(compare: &ExprCompare) -> bool {
    matches!(compare.ops.as_ref(), [op] if is_value_comparison(*op))
}

/// Only names, literals, attributes, subscripts and operators.
fn is_pure(expr: &Expr) -> bool {
    !any_over_expr(expr, |inner| match inner {
        Expr::Compare(compare) => !is_elementwise(compare),
        Expr::Name(_)
        | Expr::Attribute(_)
        | Expr::Subscript(_)
        | Expr::Slice(_)
        | Expr::Tuple(_)
        | Expr::BinOp(_)
        | Expr::UnaryOp(_) => false,
        _ => !inner.is_literal_expr(),
    })
}

/// `frame[mask]["a"].sum()`: the one kind of call that keeps the masks, as it only reads the rows
/// that a mask selected. Arguments must be literals, so `out=` cannot name an array.
fn is_reduction_of_masked_rows(call: &ExprCall, blocks: &Blocks<'_, '_>) -> bool {
    let Expr::Attribute(method) = call.func.as_ref() else {
        return false;
    };
    if !matches!(
        method.attr.as_str(),
        "sum" | "mean" | "median" | "min" | "max" | "std" | "var" | "count" | "any" | "all"
    ) || !has_only_literals(&call.arguments)
    {
        return false;
    }
    let mut receiver = method.value.as_ref();
    let mut masked = false;
    loop {
        receiver = match receiver {
            Expr::Name(_) => return masked,
            Expr::Attribute(attr) => &attr.value,
            Expr::Subscript(subscript) => {
                // Keep walking to rule out scalar lookups such as `(a, b)[n > 1]`.
                masked |= index_keys(&subscript.slice)
                    .iter()
                    .any(|key| blocks.is_row_mask(&subscript.value, key));
                &subscript.value
            }
            _ => return false,
        };
    }
}

/// The identifiers in one function, to choose names that it does not use.
struct LocalNames<'a> {
    used: FxHashSet<&'a str>,
    count: usize,
}

impl<'a> LocalNames<'a> {
    /// Returns `None` if a new local could be observed or could match another spelling.
    fn in_function(checker: &Checker<'a>, func: &StmtFunctionDef) -> Option<Self> {
        let used: FxHashSet<&str> = checker
            .tokens()
            .in_range(func.range())
            .iter()
            .filter(|token| token.kind() == TokenKind::Identifier)
            .map(|token| checker.slice(token))
            .collect();
        (!FRAME_INSPECTION.iter().any(|name| used.contains(name))
            && used.iter().all(|name| name.is_ascii()))
        .then_some(Self { used, count: 0 })
    }

    fn next_free(&mut self) -> String {
        loop {
            self.count += 1;
            let name = match self.count {
                1 => "mask".to_string(),
                count => format!("mask_{count}"),
            };
            if !self.used.contains(name.as_str()) {
                return name;
            }
        }
    }
}

/// Write `mask = ...` before the statement of the first mask, and read `mask` at every place.
fn bind_once(checker: &Checker<'_>, mask: &Mask<'_>, names: &mut LocalNames<'_>) -> Option<Fix> {
    let anchor = mask.anchor?;
    let source = checker.source();
    let indentation = indentation_at_offset(anchor.start(), source)?;
    let sites = || std::iter::once(mask.first).chain(mask.repeats.iter().copied());
    if checker
        .indexer()
        .preceded_by_multi_statement_line(anchor, source)
        || sites().any(|site| source.contains_line_break(site.range()))
    {
        return None;
    }
    let name = names.next_free();
    let binding = format!(
        "{name} = {}{}{indentation}",
        checker.slice(mask.first),
        checker.stylist().line_ending().as_str(),
    );
    Some(Fix::unsafe_edits(
        Edit::insertion(binding, anchor.start()),
        sites().map(|site| Edit::range_replacement(name.clone(), site.range())),
    ))
}
