use ruff_diagnostics::Fix;
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::helpers::{any_over_body, any_over_expr};
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{Comprehension, Expr, ExprCall, Operator, Stmt, StmtFor};
use ruff_python_semantic::{BindingKind, SemanticModel};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::{Checker, expr_head_name};
use crate::edits::has_class_scope_name_collision;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{ambiguous_class_binding, int_value, is_unshadowed_builtin};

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
            if !rows.is_slow_statement(checker, statement) {
                return;
            }
            let range = match rows.kind {
                RowKind::Number(_) => statement.range(),
                _ => statement.iter.range(),
            };
            let fix = match rows.kind {
                RowKind::Number(NumberSource::Shape) => None,
                _ => column_of_statement(checker, rows, statement),
            };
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
enum NumberSource {
    /// `range(len(df))`.
    Len,
    /// `range(df.shape[0])`.
    Shape,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RowKind {
    /// `(label, row)` from `df.iterrows()`.
    Series,
    /// `row` from `df.itertuples()`.
    Tuple,
    /// `row` from `df.to_dict("records")`.
    Record,
    /// `i` from `range(len(df))` or `range(df.shape[0])`.
    Number(NumberSource),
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
            Self::Number(_) => {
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
            if let Some(frame) = builtin_argument(checker, length, "len") {
                return Some(Self {
                    frame,
                    kind: RowKind::Number(NumberSource::Len),
                });
            }
            let frame = shape_row_frame(checker, iterable, length)?;
            return Some(Self {
                frame,
                kind: RowKind::Number(NumberSource::Shape),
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
    fn is_slow_statement(self, checker: &Checker<'_>, statement: &StmtFor) -> bool {
        let body = &statement.body;
        match self.kind {
            RowKind::Series => true,
            RowKind::Tuple | RowKind::Record => {
                !any_over_body(body, appends_tuple)
                    && !any_over_body(body, |expr| passes_row(expr, &statement.target))
            }
            RowKind::Number(NumberSource::Len) => {
                any_over_body(body, |expr| self.is_read_by_number(expr, &statement.target))
            }
            RowKind::Number(NumberSource::Shape) => {
                !statement.is_async && self.has_shape_indexer_load(checker, body, &statement.target)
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
            RowKind::Number(_) => false,
        }
    }

    fn is_frame(self, expr: &Expr) -> bool {
        ComparableExpr::from(expr) == ComparableExpr::from(self.frame)
    }

    fn has_shape_indexer_load(self, checker: &Checker<'_>, body: &[Stmt], target: &Expr) -> bool {
        let Some(target) = target.as_name_expr() else {
            return false;
        };
        let mut finder = ShapeLoadFinder {
            checker,
            rows: self,
            target_range: target.range(),
            found: false,
        };
        finder.visit_body(body);
        finder.found
    }

    fn is_shape_indexer_load(
        self,
        semantic: &SemanticModel<'_>,
        expr: &Expr,
        target_range: TextRange,
    ) -> bool {
        let Expr::Subscript(subscript) = expr else {
            return false;
        };
        if !subscript.ctx.is_load() {
            return false;
        }
        let Expr::Attribute(indexer) = subscript.value.as_ref() else {
            return false;
        };
        if !matches!(indexer.attr.as_str(), "iloc" | "loc" | "at" | "iat")
            || !same_repeatable_expr(semantic, self.frame, &indexer.value)
        {
            return false;
        }
        let row_index = match subscript.slice.as_ref() {
            Expr::Tuple(tuple) => match tuple.elts.first() {
                Some(first) => first,
                None => return false,
            },
            slice => slice,
        };
        self.is_target_row_index(semantic, row_index, target_range)
    }

    fn is_target_row_index(
        self,
        semantic: &SemanticModel<'_>,
        expr: &Expr,
        target_range: TextRange,
    ) -> bool {
        if is_target_load(semantic, expr, target_range) {
            return true;
        }
        let Some((value, index)) = single_index(expr) else {
            return false;
        };
        matches!(
            value,
            Expr::Attribute(attr)
                if attr.attr.as_str() == "index"
                    && same_repeatable_expr(semantic, self.frame, &attr.value)
        ) && is_target_load(semantic, index, target_range)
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
            RowKind::Number(_) => {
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

/// `frame` in `range(frame.shape[0])`, guarded against non-repeatable receivers and
/// shadowed or ambiguous `range`.
fn shape_row_frame<'a>(
    checker: &Checker<'_>,
    iterable: &Expr,
    length: &'a Expr,
) -> Option<&'a Expr> {
    let Expr::Subscript(subscript) = length else {
        return None;
    };
    if int_value(&subscript.slice) != Some(0) {
        return None;
    }
    let Expr::Attribute(shape) = subscript.value.as_ref() else {
        return None;
    };
    if shape.attr.as_str() != "shape" || !is_repeatable_receiver(&shape.value) {
        return None;
    }
    let call = iterable.as_call_expr()?;
    is_unambiguous_builtin(checker, &call.func, "range").then_some(shape.value.as_ref())
}

fn is_unambiguous_builtin(checker: &Checker<'_>, func: &Expr, builtin: &str) -> bool {
    if ambiguous_class_binding(checker, func) {
        return false;
    }
    let semantic = checker.semantic();
    if let Expr::Name(name) = func
        && name.id.as_str() == builtin
        && semantic
            .resolve_name(name)
            .is_some_and(|id| semantic.binding(id).kind.is_builtin())
        && is_unshadowed_builtin(checker, builtin)
    {
        return true;
    }
    checker.resolves_unambiguously_to_module(func, "builtins")
        && expr_head_name(func)
            .zip(checker.eager_head_binding_scope(func))
            .is_some_and(|(head, scope)| {
                !has_class_scope_name_collision(checker.semantic(), &head.id)
                    && !checker.is_shadowed_by_active_type_param(&head.id, Some(scope))
            })
}

fn is_target_load(semantic: &SemanticModel<'_>, expr: &Expr, target_range: TextRange) -> bool {
    let Some(name) = expr.as_name_expr() else {
        return false;
    };
    semantic.resolve_name(name).is_some_and(|id| {
        let binding = semantic.binding(id);
        matches!(binding.kind, BindingKind::LoopVar) && binding.range() == target_range
    })
}

/// Structural and binding-level equality for two repeatable receiver expressions.
fn same_repeatable_expr(semantic: &SemanticModel<'_>, left: &Expr, right: &Expr) -> bool {
    match (left, right) {
        (Expr::Name(a), Expr::Name(b)) => {
            a.id == b.id && semantic.resolve_name(a) == semantic.resolve_name(b)
        }
        (Expr::Attribute(a), Expr::Attribute(b)) => {
            a.attr.as_str() == b.attr.as_str() && same_repeatable_expr(semantic, &a.value, &b.value)
        }
        (Expr::Subscript(a), Expr::Subscript(b)) => {
            same_repeatable_expr(semantic, &a.value, &b.value)
                && same_repeatable_expr(semantic, &a.slice, &b.slice)
        }
        (Expr::Tuple(a), Expr::Tuple(b)) => {
            a.elts.len() == b.elts.len()
                && a.elts
                    .iter()
                    .zip(&b.elts)
                    .all(|(x, y)| same_repeatable_expr(semantic, x, y))
        }
        _ => ComparableExpr::from(left) == ComparableExpr::from(right),
    }
}

struct ShapeLoadFinder<'a, 'b, 'c> {
    checker: &'b Checker<'c>,
    rows: Rows<'a>,
    target_range: TextRange,
    found: bool,
}

impl ShapeLoadFinder<'_, '_, '_> {
    /// A loop or a consuming builtin iterates this generator now. Nested generators
    /// in its element or filters still follow their own evaluation rules.
    fn visit_iterable(&mut self, expr: &Expr) {
        if expr.is_generator_expr() {
            visitor::walk_expr(self, expr);
        } else {
            self.visit_expr(expr);
        }
    }

    fn consumes_generator(&self, call: &ExprCall) -> bool {
        let [Expr::Generator(_), ..] = &*call.arguments.args else {
            return false;
        };
        let Some(name) = self.checker.semantic().resolve_builtin_symbol(&call.func) else {
            return false;
        };
        match name {
            "all" | "any" | "dict" | "frozenset" | "list" | "next" | "set" | "sorted" | "sum"
            | "tuple" => (),
            "min" | "max" if call.arguments.args.len() == 1 => (),
            _ => return false,
        }
        is_unambiguous_builtin(self.checker, &call.func, name)
    }
    fn visit_param_defaults(&mut self, params: &ruff_python_ast::Parameters) {
        for param in params
            .posonlyargs
            .iter()
            .chain(&params.args)
            .chain(&params.kwonlyargs)
        {
            if let Some(default) = &param.default {
                self.visit_expr(default);
            }
        }
    }
}

impl<'a> Visitor<'a> for ShapeLoadFinder<'_, '_, '_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if self.found {
            return;
        }
        match stmt {
            Stmt::FunctionDef(f) => self.visit_param_defaults(&f.parameters),
            Stmt::ClassDef(_) | Stmt::TypeAlias(_) => (),
            Stmt::For(inner) => {
                self.visit_iterable(&inner.iter);
                self.visit_expr(&inner.target);
                self.visit_body(&inner.body);
                self.visit_body(&inner.orelse);
            }
            _ => visitor::walk_stmt(self, stmt),
        }
    }

    fn visit_annotation(&mut self, _expr: &'a Expr) {}

    fn visit_comprehension(&mut self, clause: &'a Comprehension) {
        self.visit_iterable(&clause.iter);
        self.visit_expr(&clause.target);
        for condition in &clause.ifs {
            self.visit_expr(condition);
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if self.found {
            return;
        }
        if self
            .rows
            .is_shape_indexer_load(self.checker.semantic(), expr, self.target_range)
        {
            self.found = true;
            return;
        }
        match expr {
            Expr::Lambda(lambda) => {
                if let Some(params) = &lambda.parameters {
                    self.visit_param_defaults(params);
                }
            }
            Expr::Generator(generator) => {
                // Creating a generator evaluates only the outermost iterable.
                if let Some(first) = generator.generators.first() {
                    self.visit_expr(&first.iter);
                }
            }
            Expr::Starred(starred) => self.visit_iterable(&starred.value),
            Expr::Call(call) if self.consumes_generator(call) => {
                self.visit_iterable(&call.arguments.args[0]);
                for arg in &call.arguments.args[1..] {
                    self.visit_expr(arg);
                }
                for keyword in &call.arguments.keywords {
                    self.visit_keyword(keyword);
                }
            }
            _ => visitor::walk_expr(self, expr),
        }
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
