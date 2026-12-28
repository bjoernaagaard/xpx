use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{Expr, ExprCall, Number, Stmt};
use ruff_python_semantic::ScopeKind;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-row-lag-on-time-series",
    name: "polars-row-lag-on-time-series",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Avoid row-counted lags or rolling windows on unregularized Polars time series.",
};

const SHIFT_MESSAGE: &str = "Row-counted .shift(), .diff(), or .pct_change() on a Polars time-series scope shifts across missing timestamps instead of calendar time. Regularize the grid with .upsample(time_column=..., every=...) first, or use .group_by_dynamic(...) / .join_asof(...).";

const ROLLING_MESSAGE: &str = "Row-counted .rolling_*() on a Polars time-series scope counts rows rather than calendar duration, so missing timestamps stretch the window across gaps. Use .rolling_*_by(by=..., window_size=\"...\") or regularize first with .upsample(time_column=..., every=...).";

const TIME_SORT_COLUMNS: &[&str] = &[
    "date",
    "ds",
    "day",
    "time",
    "timestamp",
    "datetime",
    "ts",
    "dt",
];

pub(crate) fn is_lag_method(name: &str) -> bool {
    matches!(name, "shift" | "diff" | "pct_change")
}

pub(crate) fn is_rolling_method(name: &str) -> bool {
    matches!(
        name,
        "rolling_mean"
            | "rolling_sum"
            | "rolling_std"
            | "rolling_var"
            | "rolling_min"
            | "rolling_max"
            | "rolling_median"
            | "rolling_quantile"
            | "rolling_skew"
    )
}

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return;
    };
    let method = attr.attr.as_str();
    let message = if is_lag_method(method) {
        if !has_row_lag_args(call) {
            return;
        }
        SHIFT_MESSAGE
    } else if is_rolling_method(method) {
        if !has_row_rolling_args(call) {
            return;
        }
        ROLLING_MESSAGE
    } else {
        return;
    };

    if is_unregularized_polars_time_scope(checker) {
        checker.report(&RULE, call.range(), message);
    }
}

fn is_int_literal(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::NumberLiteral(num) if matches!(num.value, Number::Int(_))
    )
}

fn is_int_or_unary_int(expr: &Expr) -> bool {
    match expr {
        Expr::NumberLiteral(num) => matches!(num.value, Number::Int(_)),
        Expr::UnaryOp(unary) => is_int_literal(&unary.operand),
        _ => false,
    }
}

fn has_row_lag_args(call: &ExprCall) -> bool {
    if call.arguments.is_empty() {
        return true;
    }
    if call.arguments.args.first().is_some_and(is_int_or_unary_int) {
        return true;
    }
    call.arguments
        .find_keyword("n")
        .is_some_and(|kw| is_int_or_unary_int(&kw.value))
}

fn has_row_rolling_args(call: &ExprCall) -> bool {
    if call.arguments.args.first().is_some_and(is_int_literal) {
        return true;
    }
    call.arguments
        .find_keyword("window_size")
        .is_some_and(|kw| is_int_literal(&kw.value))
}

fn is_unregularized_polars_time_scope(checker: &Checker<'_>) -> bool {
    let enclosing_func = checker
        .semantic()
        .scopes
        .ancestor_ids(checker.semantic().scope_id)
        .find_map(|sid| match checker.semantic().scopes[sid].kind {
            ScopeKind::Function(func) => Some(func),
            _ => None,
        });

    let mut scanner = TimeScopeScanner {
        checker,
        has_time_evidence: false,
        has_regularization: false,
    };

    if let Some(func) = enclosing_func {
        scanner.visit_parameters(&func.parameters);
        if let Some(returns) = &func.returns {
            scanner.visit_annotation(returns);
        }
        scanner.visit_body(&func.body);
    } else {
        scanner.visit_body(checker.module_body());
    }

    scanner.has_time_evidence && !scanner.has_regularization
}

struct TimeScopeScanner<'a, 'b> {
    checker: &'b Checker<'a>,
    has_time_evidence: bool,
    has_regularization: bool,
}

impl<'a> Visitor<'a> for TimeScopeScanner<'a, '_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if self.has_regularization {
            return;
        }
        visitor::walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if self.has_regularization {
            return;
        }
        match expr {
            Expr::Call(call) => {
                self.inspect_call(call);
                visitor::walk_expr(self, expr);
            }
            Expr::Attribute(attr) => {
                if matches!(attr.attr.as_str(), "Datetime" | "Date")
                    && self
                        .checker
                        .resolves_unambiguously_to_module(&attr.value, "polars")
                {
                    self.has_time_evidence = true;
                }
                visitor::walk_expr(self, expr);
            }
            Expr::Name(_) => {
                if !self.has_time_evidence
                    && self
                        .checker
                        .resolves_unambiguously_to_module(expr, "polars")
                    && let Some(qname) = self.checker.semantic().resolve_qualified_name(expr)
                    && matches!(qname.segments().last(), Some(&"Datetime" | &"Date"))
                {
                    self.has_time_evidence = true;
                }
            }
            _ => visitor::walk_expr(self, expr),
        }
    }
}

impl<'a> TimeScopeScanner<'a, '_> {
    fn inspect_call(&mut self, call: &'a ExprCall) {
        match call.func.as_ref() {
            Expr::Name(_) => {
                if self
                    .checker
                    .resolves_unambiguously_to_module(call.func.as_ref(), "polars")
                    && let Some(qname) = self
                        .checker
                        .semantic()
                        .resolve_qualified_name(call.func.as_ref())
                    && matches!(
                        qname.segments().last(),
                        Some(&"datetime_range" | &"date_range")
                    )
                {
                    self.has_time_evidence = true;
                }
            }
            Expr::Attribute(attr) => {
                let method = attr.attr.as_str();
                if matches!(method, "upsample" | "group_by_dynamic" | "join_asof") {
                    self.has_regularization = true;
                    return;
                }
                if matches!(method, "datetime_range" | "date_range") {
                    self.has_time_evidence = true;
                    return;
                }
                if matches!(method, "to_datetime" | "to_date" | "strptime")
                    && matches!(
                        attr.value.as_ref(),
                        Expr::Attribute(inner) if inner.attr.as_str() == "str"
                    )
                {
                    self.has_time_evidence = true;
                    return;
                }
                if method == "sort" && arguments_contain_time_column(&call.arguments) {
                    self.has_time_evidence = true;
                }
            }
            _ => {}
        }
    }
}

fn arguments_contain_time_column(args: &ruff_python_ast::Arguments) -> bool {
    struct TimeColFinder {
        found: bool,
    }
    impl<'a> Visitor<'a> for TimeColFinder {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if self.found {
                return;
            }
            if let Expr::StringLiteral(lit) = expr
                && TIME_SORT_COLUMNS.contains(&lit.value.to_str())
            {
                self.found = true;
                return;
            }
            visitor::walk_expr(self, expr);
        }
    }
    let mut finder = TimeColFinder { found: false };
    finder.visit_arguments(args);
    finder.found
}
