//! Columns that the steps of a pipeline read and add, shared by `pandas/step-reads-later-column`
//! and `pandas/step-joins-existing-column`.
//!
//! A step is a top-level function of one parameter whose every statement and expression is in the
//! short list below. Anything else makes the step unknown, and an unknown step or statement in a
//! pipeline drops all that is known about every frame. No operation in the list removes a column,
//! so a column that a step read or added is still there in each later known step.

use ruff_python_ast::helpers::{any_over_body, is_compound_statement, is_docstring_stmt};
use ruff_python_ast::{Expr, ExprCall, ExprSubscript, Stmt, StmtFunctionDef, UnaryOp};
use ruff_python_semantic::ScopeId;
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::FxHashMap;

use crate::checker::Checker;

use super::{
    has_only_literals, is_pandas_function, is_value_comparison, method_call,
    step_joins_existing_column, step_reads_later_column,
};

pub fn check(checker: &mut Checker<'_>) {
    if !checker.is_rule_enabled(&step_reads_later_column::RULE)
        && !checker.is_rule_enabled(&step_joins_existing_column::RULE)
    {
        return;
    }
    let steps = known_steps(checker);
    if steps.values().all(|step| step.joins.is_empty()) {
        return;
    }
    let mut pipelines = Pipelines {
        checker,
        steps: &steps,
        frames: FxHashMap::default(),
        reads_later: Vec::new(),
        joins_existing: Vec::new(),
    };
    pipelines.run(checker.module_body());
    for function in plain_functions(checker.module_body()) {
        if !function.body.iter().any(is_compound_statement)
            && !any_over_body(&function.body, |expr| {
                matches!(expr, Expr::Yield(_) | Expr::YieldFrom(_))
            })
            && let Some(scope) = checker.scope_id_for_range(function.range())
        {
            checker.with_eval_scope(scope, || pipelines.run(&function.body));
        }
    }
    let reads_later = in_source_order(pipelines.reads_later);
    let joins_existing = in_source_order(pipelines.joins_existing);
    for step in reads_later {
        step_reads_later_column::report(checker, step);
    }
    for column in joins_existing {
        step_joins_existing_column::report(checker, column);
    }
}

/// Two pipelines can run the same step.
fn in_source_order(mut ranges: Vec<TextRange>) -> Vec<TextRange> {
    ranges.sort_unstable_by_key(Ranged::start);
    ranges.dedup();
    ranges
}

/// Top-level functions without `async`, a decorator or type parameters, which can hide a name.
fn plain_functions(body: &[Stmt]) -> impl Iterator<Item = &StmtFunctionDef> {
    body.iter()
        .filter_map(Stmt::as_function_def_stmt)
        .filter(|function| {
            !function.is_async
                && function.decorator_list.is_empty()
                && function.type_params.is_none()
        })
}

/// What a step needs from its frame, and what it adds to the frame that it returns.
struct Step<'a> {
    name: TextRange,
    /// Columns that the frame must have.
    reads: Vec<&'a str>,
    /// Columns that the frame must not have, each with the place that names it.
    joins: Vec<(&'a str, TextRange)>,
    adds: Vec<&'a str>,
}

fn known_steps<'a>(checker: &Checker<'a>) -> FxHashMap<&'a str, Step<'a>> {
    let module = checker.semantic().global_scope();
    if module.uses_star_imports() {
        return FxHashMap::default();
    }
    plain_functions(checker.module_body())
        .filter(|function| {
            let name = function.name.as_str();
            module.get_all(name).count() == 1
                && !checker.externally_rebound(ScopeId::global(), name)
        })
        .filter_map(|function| {
            let scope = checker.scope_id_for_range(function.range())?;
            let step = checker.with_eval_scope(scope, || StepReader::read(checker, function))?;
            Some((function.name.as_str(), step))
        })
        .collect()
}

/// A local variable of a step.
enum Local<'a> {
    /// The frame of the step, or a copy, with the columns added so far.
    Frame(Vec<&'a str>),
    /// `pd.DataFrame(index=frame.index).assign(name=...)`.
    NewColumns(Vec<(&'a str, TextRange)>),
    /// A value computed from columns and constants.
    Value,
}

/// Reads one step. Each method returns `None` for code that is not in the list.
struct StepReader<'c, 'a> {
    checker: &'c Checker<'a>,
    locals: FxHashMap<&'a str, Local<'a>>,
    reads: Vec<&'a str>,
    joins: Vec<(&'a str, TextRange)>,
}

impl<'c, 'a> StepReader<'c, 'a> {
    fn read(checker: &'c Checker<'a>, function: &'a StmtFunctionDef) -> Option<Step<'a>> {
        let parameters = &function.parameters;
        let (([parameter], []) | ([], [parameter])) = (
            parameters.args.as_slice(),
            parameters.posonlyargs.as_slice(),
        ) else {
            return None;
        };
        if parameters.len() != 1 || parameter.default.is_some() {
            return None;
        }
        let mut reader = Self {
            checker,
            locals: FxHashMap::default(),
            reads: Vec::new(),
            joins: Vec::new(),
        };
        let frame = parameter.parameter.name.as_str();
        reader.locals.insert(frame, Local::Frame(Vec::new()));

        let (last, mut body) = function.body.split_last()?;
        if let Some((first, rest)) = body.split_first()
            && is_docstring_stmt(first)
        {
            body = rest;
        }
        for stmt in body {
            reader.statement(stmt)?;
        }
        let adds = reader.frame(last.as_return_stmt()?.value.as_deref()?)?;
        Some(Step {
            name: function.name.range(),
            reads: reader.reads,
            joins: reader.joins,
            adds,
        })
    }

    fn statement(&mut self, stmt: &'a Stmt) -> Option<()> {
        let (target, value) = single_assignment(stmt)?;
        match target {
            Expr::Name(name) => {
                let local = self.local(value)?;
                self.locals.insert(name.id.as_str(), local);
            }
            Expr::Subscript(subscript) => {
                self.value(value, None)?;
                let name = subscript.value.as_name_expr()?.id.as_str();
                let Local::Frame(added) = self.locals.get_mut(name)? else {
                    return None;
                };
                added.push(string(&subscript.slice)?);
            }
            _ => return None,
        }
        Some(())
    }

    fn local(&mut self, value: &'a Expr) -> Option<Local<'a>> {
        match method_call(value).map(|(method, _)| (method.attr.as_str(), &method.value)) {
            Some(("assign", receiver)) if is_frame_constructor(self.checker, receiver) => {
                self.new_columns(value).map(Local::NewColumns)
            }
            Some(("assign" | "join" | "copy", _)) => self.frame(value).map(Local::Frame),
            _ => self.column_value(value, None).map(|()| Local::Value),
        }
    }

    /// The columns added to the frame of the step in `frame`, `frame.copy()`,
    /// `frame.assign(name=...)` or `frame.join(new)`.
    fn frame(&mut self, expr: &'a Expr) -> Option<Vec<&'a str>> {
        if let Expr::Name(name) = expr {
            return match self.locals.get(name.id.as_str())? {
                Local::Frame(added) => Some(added.clone()),
                _ => None,
            };
        }
        let (method, arguments) = method_call(expr)?;
        let mut added = self.frame(&method.value)?;
        match (method.attr.as_str(), arguments.args.as_ref()) {
            ("copy", []) if arguments.keywords.is_empty() => {}
            ("assign", []) => {
                for keyword in &arguments.keywords {
                    let column = keyword.arg.as_deref()?;
                    self.column_value(&keyword.value, Some(&added))?;
                    added.push(column);
                }
            }
            // Any other argument could add a suffix or change what the join does.
            ("join", [other]) if arguments.keywords.is_empty() => {
                for (column, site) in self.new_columns(other)? {
                    if added.contains(&column) {
                        return None;
                    }
                    self.joins.push((column, site));
                    added.push(column);
                }
            }
            _ => return None,
        }
        Some(added)
    }

    /// The columns of `pd.DataFrame(index=frame.index).assign(name=...)`, or of a variable for it.
    fn new_columns(&mut self, expr: &'a Expr) -> Option<Vec<(&'a str, TextRange)>> {
        if let Expr::Name(name) = expr {
            return match self.locals.get(name.id.as_str())? {
                Local::NewColumns(columns) => Some(columns.clone()),
                _ => None,
            };
        }
        let (method, arguments) = method_call(expr)?;
        if method.attr.as_str() != "assign"
            || !arguments.args.is_empty()
            || !is_frame_constructor(self.checker, &method.value)
        {
            return None;
        }
        let constructor = &method.value.as_call_expr()?.arguments;
        let ([], [index]) = (constructor.args.as_ref(), constructor.keywords.as_ref()) else {
            return None;
        };
        if index.arg.as_deref() != Some("index") {
            return None;
        }
        self.value(&index.value, None)?;
        arguments
            .keywords
            .iter()
            .map(|keyword| {
                self.column_value(&keyword.value, None)?;
                Some((keyword.arg.as_deref()?, keyword.range()))
            })
            .collect()
    }

    /// Like [`Self::value`], without a bare global: `assign` calls a function that it gets.
    fn column_value(&mut self, expr: &'a Expr, added: Option<&[&'a str]>) -> Option<()> {
        if self.is_global(expr) {
            return None;
        }
        self.value(expr, added)
    }

    fn is_global(&self, expr: &Expr) -> bool {
        expr.as_name_expr()
            .is_some_and(|name| !self.locals.contains_key(name.id.as_str()))
    }

    /// Collect the columns that a value reads. `added` holds the columns that `pd.col` can see
    /// beside those of the frame, inside `frame.assign(...)`.
    fn value(&mut self, expr: &'a Expr, added: Option<&[&'a str]>) -> Option<()> {
        match expr {
            _ if expr.is_literal_expr() => Some(()),
            // A frame on its own could be changed under another name.
            Expr::Name(name) => {
                matches!(self.locals.get(name.id.as_str()), None | Some(Local::Value)).then_some(())
            }
            Expr::BinOp(binary) => {
                self.value(&binary.left, added)?;
                self.value(&binary.right, added)
            }
            // `not` tests the truth of the expression object without evaluating the column.
            Expr::UnaryOp(unary) if unary.op != UnaryOp::Not => self.value(&unary.operand, added),
            // `is` and `in` do not evaluate `pd.col` or compare the values of a column.
            Expr::Compare(compare) if matches!(compare.ops.as_ref(), [op] if is_value_comparison(*op)) => {
                compare
                    .operands
                    .iter()
                    .try_for_each(|operand| self.value(operand, added))
            }
            Expr::Attribute(attr) if attr.attr.as_str() == "index" => {
                self.added_to(&attr.value).map(|_| ())
            }
            Expr::Subscript(subscript) => self.column(subscript),
            Expr::Call(call) => self.call(call, added),
            _ => None,
        }
    }

    /// `frame["name"]`, `frame.loc[:, "name"]` or `frame.loc[frame["key"] > 1, "name"]`.
    fn column(&mut self, subscript: &'a ExprSubscript) -> Option<()> {
        let (frame, column) = match (subscript.value.as_ref(), subscript.slice.as_ref()) {
            (Expr::Attribute(loc), Expr::Tuple(key)) if loc.attr.as_str() == "loc" => {
                let [rows, column] = key.elts.as_slice() else {
                    return None;
                };
                let all_rows = matches!(
                    rows,
                    Expr::Slice(rows)
                        if rows.lower.is_none() && rows.upper.is_none() && rows.step.is_none()
                );
                if !all_rows {
                    // `frame.loc["key", "name"]` can be one row of a MultiIndex.
                    let mask = rows.as_compare_expr()?;
                    if !mask.operands.first()?.is_subscript_expr() {
                        return None;
                    }
                    self.value(rows, None)?;
                }
                (loc.value.as_ref(), column)
            }
            (frame, column) => (frame, column),
        };
        let column = string(column)?;
        if !self.added_to(frame)?.contains(&column) {
            self.reads.push(column);
        }
        Some(())
    }

    /// `pd.col("name")` inside `frame.assign(...)`, or a method of a column with literal arguments.
    fn call(&mut self, call: &'a ExprCall, added: Option<&[&'a str]>) -> Option<()> {
        let arguments = &call.arguments;
        if is_pandas_function(self.checker, &call.func, "col") {
            let ([column], []) = (arguments.args.as_ref(), arguments.keywords.as_ref()) else {
                return None;
            };
            let column = string(column)?;
            if !added?.contains(&column) {
                self.reads.push(column);
            }
            return Some(());
        }
        let method = call.func.as_attribute_expr()?;
        let is_known = matches!(
            method.attr.as_str(),
            "abs"
                | "astype"
                | "clip"
                | "cumsum"
                | "diff"
                | "fillna"
                | "max"
                | "mean"
                | "median"
                | "min"
                | "round"
                | "shift"
                | "std"
                | "sum"
        ) && has_only_literals(arguments);
        if !is_known {
            return None;
        }
        // The method of a global can do anything.
        self.column_value(&method.value, added)
    }

    /// The columns added so far to the frame that `expr` names.
    fn added_to(&self, expr: &Expr) -> Option<&[&'a str]> {
        match self.locals.get(expr.as_name_expr()?.id.as_str())? {
            Local::Frame(added) => Some(added),
            _ => None,
        }
    }
}

/// `target = value` or `target: T = value`.
fn single_assignment(stmt: &Stmt) -> Option<(&Expr, &Expr)> {
    match stmt {
        Stmt::Assign(assign) => match assign.targets.as_slice() {
            [target] => Some((target, &assign.value)),
            _ => None,
        },
        Stmt::AnnAssign(assign) => Some((&assign.target, assign.value.as_deref()?)),
        _ => None,
    }
}

fn string(expr: &Expr) -> Option<&str> {
    expr.as_string_literal_expr()
        .map(|literal| literal.value.to_str())
}

fn is_frame_constructor(checker: &Checker<'_>, expr: &Expr) -> bool {
    expr.as_call_expr()
        .is_some_and(|call| is_pandas_function(checker, &call.func, "DataFrame"))
}

/// What the known steps so far say about one frame.
#[derive(Clone, Default)]
struct Frame<'a> {
    /// Columns that a step read before any step added them, with the name of that step.
    reads: Vec<(&'a str, TextRange)>,
    adds: Vec<&'a str>,
}

struct Pipelines<'c, 'a> {
    checker: &'c Checker<'a>,
    steps: &'c FxHashMap<&'a str, Step<'a>>,
    frames: FxHashMap<&'a str, Frame<'a>>,
    reads_later: Vec<TextRange>,
    joins_existing: Vec<TextRange>,
}

impl<'c, 'a> Pipelines<'c, 'a> {
    fn run(&mut self, body: &'a [Stmt]) {
        self.frames.clear();
        for stmt in body {
            match stmt {
                Stmt::Expr(statement) if statement.value.is_literal_expr() => {}
                Stmt::Expr(statement) => {
                    self.pipe(&statement.value);
                }
                Stmt::Return(statement) => {
                    if let Some(value) = &statement.value {
                        self.pipe(value);
                    }
                    break;
                }
                _ => {
                    if let Some((Expr::Name(name), value)) = single_assignment(stmt) {
                        let frame = self.pipe(value);
                        self.frames.insert(name.id.as_str(), frame);
                    } else {
                        self.frames.clear();
                    }
                }
            }
        }
        self.frames.clear();
    }

    /// Follow a frame through `frame.pipe(step)` and `step(frame)`. Any other expression can
    /// change any frame.
    fn pipe(&mut self, expr: &'a Expr) -> Frame<'a> {
        match expr {
            Expr::Name(name) => {
                return self
                    .frames
                    .get(name.id.as_str())
                    .cloned()
                    .unwrap_or_default();
            }
            Expr::Call(call) => {
                if let Some((source, function)) = application(call) {
                    let input = self.pipe(source);
                    if let Some(step) = self.step(function) {
                        return self.apply(step, input);
                    }
                } else if let Expr::Attribute(method) = call.func.as_ref() {
                    self.pipe(&method.value);
                }
            }
            _ => {}
        }
        self.frames.clear();
        Frame::default()
    }

    fn step(&self, function: &'a Expr) -> Option<&'c Step<'a>> {
        let name = function.as_name_expr()?.id.as_str();
        // A local variable or parameter can hide the function.
        (self.checker.eager_head_binding_scope(function) == Some(ScopeId::global()))
            .then(|| self.steps.get(name))
            .flatten()
    }

    fn apply(&mut self, step: &Step<'a>, mut frame: Frame<'a>) -> Frame<'a> {
        for (column, site) in &step.joins {
            if frame.adds.contains(column) {
                self.joins_existing.push(*site);
            } else {
                let readers = frame.reads.iter().filter(|(read, _)| read == column);
                self.reads_later.extend(readers.map(|(_, name)| *name));
            }
        }
        for column in &step.reads {
            if !frame.adds.contains(column) {
                frame.reads.push((column, step.name));
            }
        }
        frame.adds.extend(&step.adds);
        frame
    }
}

/// The frame and the function in `frame.pipe(function)` or `function(frame)`.
fn application(call: &ExprCall) -> Option<(&Expr, &Expr)> {
    let ([argument], []) = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return None;
    };
    if argument.is_starred_expr() {
        return None;
    }
    match call.func.as_ref() {
        Expr::Attribute(method) if method.attr.as_str() == "pipe" => {
            Some((&method.value, argument))
        }
        Expr::Name(_) => Some((argument, &call.func)),
        _ => None,
    }
}
