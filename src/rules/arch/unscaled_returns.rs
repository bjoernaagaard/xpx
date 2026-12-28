use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
use ruff_python_ast::{Expr, ExprCall, Operator, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::{MODEL_CONSTRUCTORS, has_keyword_unpacking, last_identifier};

pub static RULE: RuleMeta = RuleMeta {
    id: "arch/unscaled-returns",
    name: "unscaled-returns",
    pack: Pack::Arch,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Scale decimal returns before giving them to an `arch` model.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, name: &str) {
    if !MODEL_CONSTRUCTORS.contains(&name) || !checker.is_rule_enabled(&RULE) {
        return;
    }
    let arguments = &call.arguments;
    if arguments.find_keyword("rescale").is_some()
        || has_keyword_unpacking(arguments)
        || arguments.args.iter().any(Expr::is_starred_expr)
    {
        return;
    }
    let Some(series) = arguments.find_argument_value("y", 0) else {
        return;
    };
    if !is_unscaled(checker, series) {
        return;
    }
    let message = format!(
        "{} gets returns as decimals here, straight from pct_change or a log difference, with no rescale. On daily S&P 500 returns arch 9.0.0 then warned DataScaleWarning, the optimizer stopped with code 4, and mu came back as 4.02 where the same returns in percent gave 0.056. Multiply the returns by 100, or pass rescale=True and read the scale from the result.",
        checker.slice(&*call.func),
    );
    let edit =
        Edit::range_replacement(format!("({}) * 100", checker.slice(series)), series.range());
    checker.report_with_fix(&RULE, call.range(), message, Fix::unsafe_edit(edit));
}

fn is_unscaled<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    if is_decimal_returns(expr) || is_returns_variable(checker, expr) {
        return true;
    }
    let Expr::Call(call) = expr else {
        return false;
    };
    let Expr::Attribute(func) = call.func.as_ref() else {
        return false;
    };
    is_unit_preserving_method(func.attr.as_str())
        && is_returns_variable(checker, &func.value)
        && !any_over_expr(expr, |inner| {
            matches!(inner, Expr::Starred(_))
                || matches!(inner, Expr::BinOp(op) if matches!(op.op, Operator::Mult | Operator::Pow))
        })
}

fn is_unit_preserving_method(name: &str) -> bool {
    matches!(name, "dropna" | "fillna" | "copy" | "squeeze" | "to_numpy")
}

/// Returns `true` for a returns expression followed only by steps that keep its unit.
///
/// A bare trailing `.values` is not read at the top level, which is what the rule spec tests.
fn is_decimal_returns(expr: &Expr) -> bool {
    is_returns_core(expr)
        || (matches!(expr, Expr::Call(_) | Expr::Subscript(_)) && keeps_returns_unit(expr))
}

fn keeps_returns_unit(mut expr: &Expr) -> bool {
    loop {
        if is_returns_core(expr) {
            return true;
        }
        expr = match expr {
            Expr::Call(call) => match call.func.as_ref() {
                Expr::Attribute(func) if is_unit_preserving_method(func.attr.as_str()) => {
                    &func.value
                }
                _ => return false,
            },
            Expr::Subscript(subscript) => &subscript.value,
            Expr::Attribute(attr) if matches!(attr.attr.as_str(), "iloc" | "loc" | "values") => {
                &attr.value
            }
            _ => return false,
        };
    }
}

/// Returns `true` for `x.pct_change()`, `log(x).diff()`, `log(x / x.shift())` and
/// `log(x) - log(x.shift())`.
fn is_returns_core(expr: &Expr) -> bool {
    match expr {
        Expr::Call(call) => {
            if let Expr::Attribute(func) = call.func.as_ref() {
                match func.attr.as_str() {
                    "pct_change" => return true,
                    "diff" => return is_log_series(&func.value),
                    _ => {}
                }
            }
            last_identifier(&call.func) == Some("log")
                && call.arguments.args.iter().any(|arg| {
                    matches!(arg, Expr::BinOp(op) if op.op == Operator::Div && has_shift(&op.right))
                })
        }
        Expr::BinOp(op) => {
            op.op == Operator::Sub
                && is_log_call(&op.left)
                && is_log_call(&op.right)
                && has_shift(&op.right)
        }
        _ => false,
    }
}

fn is_log_call(expr: &Expr) -> bool {
    // `log(x).shift(1)` counts as well as `log(x.shift(1))`.
    match expr {
        Expr::Call(call) => match call.func.as_ref() {
            Expr::Name(name) => name.id.as_str() == "log",
            Expr::Attribute(func) => func.attr.as_str() == "log" || is_log_call(&func.value),
            _ => false,
        },
        _ => false,
    }
}

/// Returns `true` for `np.log(x)` and `x.apply(np.log)`.
fn is_log_series(expr: &Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    if last_identifier(&call.func) == Some("log") {
        return true;
    }
    let Expr::Attribute(func) = call.func.as_ref() else {
        return false;
    };
    matches!(func.attr.as_str(), "apply" | "transform" | "pipe")
        && call.arguments.keywords.is_empty()
        && matches!(&*call.arguments.args, [Expr::Attribute(log)] if log.attr.as_str() == "log")
}

fn has_shift(expr: &Expr) -> bool {
    any_over_expr(expr, |inner| {
        matches!(inner, Expr::Call(call)
            if matches!(call.func.as_ref(), Expr::Attribute(func) if func.attr.as_str() == "shift"))
    })
}

fn is_returns_variable<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    match expr {
        Expr::Name(name) => {
            !checker.has_non_assign_binding_in_module(name.id.as_str())
                && checker.all_assignments_match(expr, is_decimal_returns)
        }
        Expr::Subscript(_) => {
            let mut scan = ColumnAssignments {
                target: ComparableExpr::from(expr),
                assigned: false,
                rescaled: false,
            };
            scan.visit_body(checker.module_body());
            scan.assigned && !scan.rescaled
        }
        _ => false,
    }
}

/// Every assignment in the file to one column such as `frame["ret"]`.
struct ColumnAssignments<'a> {
    target: ComparableExpr<'a>,
    assigned: bool,
    rescaled: bool,
}

impl<'a> ColumnAssignments<'a> {
    fn record(&mut self, target: &'a Expr, is_decimal: bool) {
        if ComparableExpr::from(target) == self.target {
            self.assigned |= is_decimal;
            self.rescaled |= !is_decimal;
        }
    }
}

impl<'a> StatementVisitor<'a> for ColumnAssignments<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::Assign(assign) => {
                let is_decimal = assign.targets.len() == 1 && is_decimal_returns(&assign.value);
                for target in &assign.targets {
                    self.record(target, is_decimal);
                }
            }
            Stmt::AugAssign(assign) => self.record(&assign.target, false),
            _ => walk_stmt(self, stmt),
        }
    }
}
