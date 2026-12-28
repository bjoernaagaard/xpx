use std::cell::Cell;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::any_over_body;
use ruff_python_ast::visitor::{Visitor, walk_expr};
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::{MODEL_CONSTRUCTORS, fit_receiver, traces_to_call};

pub static RULE: RuleMeta = RuleMeta {
    id: "arch/rescaled-units",
    name: "rescaled-units",
    pack: Pack::Arch,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Read `scale` when an `arch` model is built with `rescale=True`.",
};

const MESSAGE: &str = "rescale=True lets arch multiply the data, and the conditional volatility, the forecasts and the parameters are then in the rescaled units. On daily S&P 500 returns as decimals arch 9.0.0 chose a scale of 100, and the variance forecast was 10,000 times the variance in the units of the data. This file never reads scale from the result. Divide volatilities by it and variances by its square.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, name: &str) {
    if !MODEL_CONSTRUCTORS.contains(&name) || !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(keyword) = call.arguments.find_keyword("rescale") else {
        return;
    };
    if !matches!(&keyword.value, Expr::BooleanLiteral(literal) if literal.value)
        || !reads_attribute(checker, &["conditional_volatility", "forecast"])
        || reads_attribute(checker, &["scale"])
    {
        return;
    }
    let fix = divide_reads_fix(checker, call);
    checker.report_full(&RULE, RULE.severity, keyword.range(), MESSAGE, fix);
}

fn reads_attribute(checker: &Checker<'_>, names: &[&str]) -> bool {
    any_over_body(
        checker.module_body(),
        |expr| matches!(expr, Expr::Attribute(attr) if names.contains(&attr.attr.as_str())),
    )
}

/// Divide the volatilities and forecasts read from a named result of `constructor` by its scale.
///
/// Only reads in the function (or module) that builds the model are rewritten.
fn divide_reads_fix<'a>(checker: &Checker<'a>, constructor: &'a ExprCall) -> Option<Fix> {
    let body = checker
        .semantic()
        .current_statements()
        .find_map(|stmt| match stmt {
            Stmt::FunctionDef(function) => Some(&*function.body),
            _ => None,
        })
        .unwrap_or_else(|| checker.module_body());
    let mut reads = ScaledReads {
        checker,
        constructor,
        edits: Vec::new(),
    };
    reads.visit_body(body);
    let mut edits = reads.edits.into_iter();
    let first = edits.next()?;
    Some(Fix::unsafe_edits(first, edits))
}

struct ScaledReads<'c, 'a> {
    checker: &'c Checker<'a>,
    constructor: &'a ExprCall,
    edits: Vec<Edit>,
}

impl<'a> ScaledReads<'_, 'a> {
    /// The name and divisor of the result that `expr` reads, looking through `.iloc[...]`.
    fn divisor(&self, expr: &'a Expr) -> Option<String> {
        let mut read = expr;
        loop {
            read = match read {
                Expr::Subscript(subscript) => &subscript.value,
                Expr::Attribute(attr)
                    if matches!(attr.attr.as_str(), "iloc" | "loc" | "values") =>
                {
                    &attr.value
                }
                _ => break,
            };
        }
        let Expr::Attribute(attr) = read else {
            return None;
        };
        match attr.attr.as_str() {
            "conditional_volatility" => Some(format!("{}.scale", self.result_name(&attr.value)?)),
            "mean" => Some(format!("{}.scale", self.forecast_result(&attr.value)?)),
            "variance" | "residual_variance" => {
                Some(format!("{}.scale**2", self.forecast_result(&attr.value)?))
            }
            _ => None,
        }
    }

    fn result_name(&self, expr: &'a Expr) -> Option<&'a str> {
        let Expr::Name(name) = expr else {
            return None;
        };
        let is_this_model = |model: &'a Expr| {
            traces_to_call(self.checker, model, &|call| {
                std::ptr::eq(call, self.constructor)
            })
        };
        traces_to_call(self.checker, expr, &|call| {
            fit_receiver(call).is_some_and(is_this_model)
        })
        .then_some(name.id.as_str())
    }

    /// The result behind `result.forecast(...)`, written in place or through one variable.
    fn forecast_result(&self, expr: &'a Expr) -> Option<&'a str> {
        let result = Cell::new(None);
        let is_forecast = traces_to_call(self.checker, expr, &|call| {
            let Expr::Attribute(func) = call.func.as_ref() else {
                return false;
            };
            if func.attr.as_str() != "forecast" {
                return false;
            }
            let name = self.result_name(&func.value);
            // Every assignment has to forecast from the same result.
            name.is_some()
                && result
                    .replace(name)
                    .is_none_or(|earlier| Some(earlier) == name)
        });
        result.get().filter(|_| is_forecast)
    }
}

impl<'a> Visitor<'a> for ScaledReads<'_, 'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            return;
        }
        ruff_python_ast::visitor::walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if expr.is_lambda_expr() {
            return;
        }
        let is_load = match expr {
            Expr::Subscript(s) => s.ctx.is_load(),
            Expr::Attribute(a) => a.ctx.is_load(),
            _ => true,
        };
        if !is_load {
            walk_expr(self, expr);
            return;
        }
        let Some(divisor) = self.divisor(expr) else {
            walk_expr(self, expr);
            return;
        };
        let source = self.checker.slice(expr);
        self.edits.push(Edit::range_replacement(
            format!("({source} / {divisor})"),
            expr.range(),
        ));
    }
}
