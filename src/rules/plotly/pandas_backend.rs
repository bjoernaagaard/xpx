use ruff_python_ast::visitor::{Visitor, walk_expr, walk_keyword, walk_stmt};
use ruff_python_ast::{Expr, Keyword, Stmt};

use super::is_string;
use crate::checker::Checker;
use crate::rules::last_identifier;

/// Returns `true` if the file makes plotly the plotting backend of pandas, and names no other.
pub(super) fn is_plotly(checker: &Checker<'_>) -> bool {
    if !checker.source().contains("plotting.backend") {
        return false;
    }
    let mut backends = Backends {
        checker,
        plotly: false,
        other: false,
    };
    backends.visit_body(checker.module_body());
    backends.plotly && !backends.other
}

struct Backends<'a, 'ast> {
    checker: &'a Checker<'ast>,
    plotly: bool,
    other: bool,
}

impl Backends<'_, '_> {
    fn record(&mut self, value: Option<&Expr>) {
        if value.is_some_and(|value| is_string(value, "plotly")) {
            self.plotly = true;
        } else {
            self.other = true;
        }
    }
}

impl<'a> Visitor<'a> for Backends<'_, '_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if let Stmt::Assign(assign) = stmt
            && assign
                .targets
                .iter()
                .any(|target| is_backend_option(self.checker, target))
        {
            self.record(Some(&assign.value));
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::Call(call) = expr
            && last_identifier(&call.func) == Some("set_option")
            && self
                .checker
                .resolves_unambiguously_to_module(&call.func, "pandas")
            && let [option, values @ ..] = &*call.arguments.args
            && is_string(option, "plotting.backend")
        {
            self.record(values.first().filter(|_| call.arguments.len() == 2));
        }
        walk_expr(self, expr);
    }

    fn visit_keyword(&mut self, keyword: &'a Keyword) {
        if keyword.arg.as_deref() == Some("backend") && !is_string(&keyword.value, "plotly") {
            self.other = true;
        }
        walk_keyword(self, keyword);
    }
}

/// Match `pd.options.plotting.backend`.
fn is_backend_option(checker: &Checker<'_>, target: &Expr) -> bool {
    let Expr::Attribute(backend) = target else {
        return false;
    };
    let Expr::Attribute(plotting) = &*backend.value else {
        return false;
    };
    backend.attr.as_str() == "backend"
        && plotting.attr.as_str() == "plotting"
        && matches!(&*plotting.value, Expr::Attribute(options) if options.attr.as_str() == "options")
        && checker.resolves_unambiguously_to_module(target, "pandas")
}
