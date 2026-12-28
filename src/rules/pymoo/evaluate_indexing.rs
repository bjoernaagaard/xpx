use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::{any_over_body, is_const_false, is_const_true};
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{
    Comprehension, Expr, ExprSubscript, Number, Parameter, Stmt, StmtClassDef, StmtFunctionDef,
};
use ruff_text_size::{Ranged, TextRange};

use super::{ProblemBase, class_passes_keyword, enclosing_class, has_unpacked_keywords, inherits};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/evaluate-indexing",
    name: "evaluate-indexing",
    pack: Pack::Pymoo,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Index the input of _evaluate on the axis that the problem class gives it.",
};

/// How `_evaluate` uses the parameter that holds the input values.
struct InputUses<'a> {
    name: &'a str,
    /// `x[:, ...]` in the method itself.
    columns: Vec<&'a ExprSubscript>,
    /// `x[0]` in the method itself, except where another subscript takes it apart.
    rows: Vec<&'a ExprSubscript>,
    has_other_use: bool,
    has_loop: bool,
    nested_functions: u32,
}

pub fn check<'a>(checker: &mut Checker<'a>, function: &'a StmtFunctionDef) {
    let parameters = &function.parameters;
    let Some(input) = parameters
        .posonlyargs
        .iter()
        .chain(&parameters.args)
        .nth(1)
        .map(|parameter| &parameter.parameter.name)
    else {
        return;
    };
    let Some(class) = enclosing_class(checker) else {
        return;
    };
    let mut uses = InputUses {
        name: input.as_str(),
        columns: Vec::new(),
        rows: Vec::new(),
        has_other_use: false,
        has_loop: false,
        nested_functions: 0,
    };
    uses.visit_body(&function.body);

    if !uses.columns.is_empty()
        && inherits(checker, class, ProblemBase::Elementwise)
        && !class_passes_keyword(class, |kw| {
            kw.arg.as_deref() == Some("elementwise") && !is_const_true(&kw.value)
        })
    {
        for column in uses.columns {
            if is_parameter(checker, &column.value, input.range()) {
                report_column(checker, input.as_str(), column);
            }
        }
    }
    if !uses.rows.is_empty()
        && !uses.has_other_use
        && !uses.has_loop
        && inherits(checker, class, ProblemBase::Problem)
        && !can_be_elementwise(class)
    {
        for row in uses.rows {
            report_row(checker, input.as_str(), row);
        }
    }
}

fn report_column(checker: &mut Checker<'_>, input: &str, column: &ExprSubscript) {
    let message = format!(
        "An ElementwiseProblem gets one solution, an array with one value per variable, so {input} \
         has one dimension and this subscript raises IndexError, \"too many indices for array\". \
         Write {input}[0] for the first variable, or inherit from Problem to get the whole \
         population."
    );
    let fix = drop_first_axis(checker, column).map(Fix::unsafe_edit);
    checker.report_full(&RULE, RULE.severity, column.range(), message, fix);
}

/// Delete the `:, ` of `x[:, 0]`.
fn drop_first_axis(checker: &Checker<'_>, column: &ExprSubscript) -> Option<Edit> {
    let [all_rows, _, ..] = column.slice.as_tuple_expr()?.elts.as_slice() else {
        return None;
    };
    let mut rest = checker
        .tokens()
        .in_range(TextRange::new(all_rows.end(), column.end()))
        .iter()
        .skip_while(|token| token.kind() != TokenKind::Comma)
        .skip(1)
        .skip_while(|token| token.kind() == TokenKind::NonLogicalNewline);
    let next = rest
        .next()
        .filter(|token| token.kind() != TokenKind::Comment)?;
    Some(Edit::range_deletion(TextRange::new(
        all_rows.start(),
        next.start(),
    )))
}

fn report_row(checker: &mut Checker<'_>, input: &str, row: &ExprSubscript) {
    let index = checker.slice(&*row.slice);
    let message = format!(
        "A Problem gets the whole population, one row per solution, so {input}[{index}] is one \
         solution and not one variable. With 100 solutions of 2 variables this raised Exception, \
         \"Problem Error, F can not be set, expected shape (100, 1) but provided (2,)\". Write \
         {input}[:, {index}] for the variable, or inherit from ElementwiseProblem to get one \
         solution."
    );
    let has_comment = checker.indexer().comment_ranges().intersects(row.range());
    let fix = (!has_comment).then(|| {
        Fix::unsafe_edit(Edit::range_replacement(
            format!("{input}[:, {index}]"),
            row.range(),
        ))
    });
    checker.report_full(&RULE, RULE.severity, row.range(), message, fix);
}

/// Returns `true` if `name` still holds the argument, and not a value assigned in the method.
fn is_parameter(checker: &Checker<'_>, name: &Expr, parameter: TextRange) -> bool {
    let semantic = checker.semantic();
    name.as_name_expr()
        .and_then(|name| semantic.resolve_name(name))
        .is_some_and(|id| semantic.binding(id).range == parameter)
}

/// Returns `true` if a `Problem` class can be built to evaluate one solution at a time.
fn can_be_elementwise(class: &StmtClassDef) -> bool {
    class_passes_keyword(class, |kw| {
        matches!(
            kw.arg.as_deref(),
            Some("elementwise" | "elementwise_evaluation")
        ) && !is_const_false(&kw.value)
    }) || any_over_body(&class.body, |expr| {
        let Expr::Call(call) = expr else {
            return false;
        };
        has_unpacked_keywords(&call.arguments)
            && matches!(&*call.func, Expr::Attribute(init) if init.attr.as_str() == "__init__")
    })
}

impl<'a> InputUses<'a> {
    fn is_input(&self, expr: &Expr) -> bool {
        matches!(expr, Expr::Name(name) if name.id == self.name)
    }

    fn is_row(&self, subscript: &ExprSubscript) -> bool {
        self.is_input(&subscript.value)
            && matches!(
                &*subscript.slice,
                Expr::NumberLiteral(index) if matches!(index.value, Number::Int(_))
            )
    }

    fn is_column(&self, subscript: &ExprSubscript) -> bool {
        self.is_input(&subscript.value)
            && matches!(
                &*subscript.slice,
                Expr::Tuple(axes) if matches!(
                    axes.elts.first(),
                    Some(Expr::Slice(rows))
                        if rows.lower.is_none() && rows.upper.is_none() && rows.step.is_none()
                )
            )
    }

    /// Visit a direct part of a subscript, where `x[0]` is a fitting use of one solution.
    fn visit_subscript_part(&mut self, part: &'a Expr) {
        if !matches!(part, Expr::Subscript(row) if self.is_row(row)) {
            self.visit_expr(part);
        }
    }
}

impl<'a> Visitor<'a> for InputUses<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        self.has_loop |= matches!(stmt, Stmt::For(_) | Stmt::While(_));
        let is_function = stmt.is_function_def_stmt();
        self.nested_functions += u32::from(is_function);
        visitor::walk_stmt(self, stmt);
        self.nested_functions -= u32::from(is_function);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Subscript(subscript) if self.is_row(subscript) => {
                if self.nested_functions == 0 {
                    self.rows.push(subscript);
                }
            }
            Expr::Subscript(subscript) => {
                if self.nested_functions == 0 && self.is_column(subscript) {
                    self.columns.push(subscript);
                }
                self.visit_subscript_part(&subscript.value);
                match &*subscript.slice {
                    Expr::Tuple(axes) => {
                        for axis in &axes.elts {
                            self.visit_subscript_part(axis);
                        }
                    }
                    index => self.visit_subscript_part(index),
                }
            }
            _ => {
                self.has_loop |= expr.is_lambda_expr();
                self.has_other_use |= self.is_input(expr);
                visitor::walk_expr(self, expr);
            }
        }
    }

    fn visit_comprehension(&mut self, comprehension: &'a Comprehension) {
        self.has_loop = true;
        visitor::walk_comprehension(self, comprehension);
    }

    fn visit_parameter(&mut self, parameter: &'a Parameter) {
        self.has_other_use |= parameter.name.as_str() == self.name;
        visitor::walk_parameter(self, parameter);
    }
}
