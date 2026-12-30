use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{Expr, ExprCall, ExprContext, Stmt};
use ruff_text_size::Ranged;
use rustc_hash::FxHashSet;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::cvxpy::{is_cvxpy_symbol, unique_local_rhs};
use crate::rules::{current_suite, find_prior_assignment, previous_siblings, stmt_binds_name};

pub static RULE: RuleMeta = RuleMeta {
    id: "cvxpy/unchecked-solver-status",
    name: "unchecked-solver-status",
    pack: Pack::Cvxpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Check `problem.status` after `problem.solve()` before consuming solution values.",
};

const MESSAGE: &str = "Check the CVXPY problem status before using values from this solve.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScanOutcome {
    Continue,
    StatusChecked,
    ValueConsumed,
}

pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Stmt::Expr(expr_stmt) = stmt else {
        return;
    };
    let Expr::Call(call) = expr_stmt.value.as_ref() else {
        return;
    };
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return;
    };
    if attr.attr.as_str() != "solve" {
        return;
    }
    let Expr::Name(prob_name) = attr.value.as_ref() else {
        return;
    };

    let Some(suite) = current_suite(checker) else {
        return;
    };
    let prior = previous_siblings(&suite);

    let Some(problem_call) = find_problem_call(checker, prior, prob_name.id.as_str(), &attr.value)
    else {
        return;
    };

    let owned_vars = collect_owned_variables(checker, prior, problem_call);
    if !has_unchecked_value_consumption(suite.next_siblings(), prob_name.id.as_str(), &owned_vars) {
        return;
    }

    if let Some(fix) = build_status_check_fix(checker, stmt, prob_name.id.as_str()) {
        checker.report_with_fix(&RULE, call.range(), MESSAGE, fix);
    } else {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}

fn find_problem_call<'a, 'ast: 'a>(
    checker: &Checker<'ast>,
    prior: &'a [Stmt],
    prob_name: &str,
    prob_expr: &'a Expr,
) -> Option<&'a ExprCall> {
    if let Some(rhs) = find_prior_assignment(prior, prob_name) {
        let Expr::Call(call) = rhs else {
            return None;
        };
        return is_cvxpy_symbol(checker, &call.func, "Problem").then_some(call);
    }
    let rhs = unique_local_rhs(checker, prob_expr)?;
    let Expr::Call(call) = rhs else {
        return None;
    };
    is_cvxpy_symbol(checker, &call.func, "Problem").then_some(call)
}

fn collect_owned_variables<'a, 'ast: 'a>(
    checker: &Checker<'ast>,
    prior: &'a [Stmt],
    problem_call: &'a ExprCall,
) -> FxHashSet<&'a str> {
    struct NameCollector<'a> {
        names: Vec<&'a Expr>,
    }
    impl<'a> Visitor<'a> for NameCollector<'a> {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if matches!(expr, Expr::Name(_)) {
                self.names.push(expr);
                return;
            }
            visitor::walk_expr(self, expr);
        }
    }

    let mut collector = NameCollector { names: Vec::new() };
    collector.visit_arguments(&problem_call.arguments);

    let mut owned = FxHashSet::default();
    for expr in collector.names {
        let Expr::Name(name) = expr else {
            continue;
        };
        let rhs = find_prior_assignment(prior, name.id.as_str())
            .or_else(|| unique_local_rhs(checker, expr));
        if let Some(Expr::Call(var_call)) = rhs
            && is_cvxpy_symbol(checker, &var_call.func, "Variable")
        {
            owned.insert(name.id.as_str());
        }
    }
    owned
}

fn has_unchecked_value_consumption(
    following: &[Stmt],
    prob_name: &str,
    owned_vars: &FxHashSet<&str>,
) -> bool {
    for stmt in following {
        match scan_stmt_header(stmt, prob_name, owned_vars) {
            ScanOutcome::ValueConsumed => return true,
            ScanOutcome::StatusChecked => return false,
            ScanOutcome::Continue => {}
        }
        if stmt_binds_name(stmt, prob_name)
            || is_control_flow_boundary(stmt)
            || stmt_resolves_problem(stmt, prob_name)
        {
            return false;
        }
    }
    false
}

fn scan_stmt_header(stmt: &Stmt, prob_name: &str, owned_vars: &FxHashSet<&str>) -> ScanOutcome {
    let mut scanner = ExprScanner {
        prob_name,
        owned_vars,
        outcome: ScanOutcome::Continue,
    };
    match stmt {
        Stmt::If(s) => scanner.visit_expr(&s.test),
        Stmt::While(s) => scanner.visit_expr(&s.test),
        Stmt::For(s) => scanner.visit_expr(&s.iter),
        Stmt::With(s) => {
            for item in &s.items {
                scanner.visit_expr(&item.context_expr);
            }
        }
        Stmt::Match(s) => scanner.visit_expr(&s.subject),
        Stmt::Try(_) | Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
        Stmt::Assign(s) => {
            scanner.visit_expr(&s.value);
            for target in &s.targets {
                scanner.visit_expr(target);
            }
        }
        Stmt::AnnAssign(s) => {
            if let Some(value) = &s.value {
                scanner.visit_expr(value);
            }
        }
        Stmt::AugAssign(s) => {
            scanner.visit_expr(&s.value);
            scanner.visit_expr(&s.target);
        }
        _ => scanner.visit_stmt(stmt),
    }
    scanner.outcome
}

struct ExprScanner<'a> {
    prob_name: &'a str,
    owned_vars: &'a FxHashSet<&'a str>,
    outcome: ScanOutcome,
}

impl<'a> Visitor<'a> for ExprScanner<'_> {
    fn visit_expr(&mut self, expr: &'a Expr) {
        if self.outcome != ScanOutcome::Continue {
            return;
        }
        match expr {
            Expr::Lambda(_) => {}
            Expr::Attribute(attr) => {
                if matches!(attr.ctx, ExprContext::Load)
                    && let Expr::Name(base) = attr.value.as_ref()
                {
                    let base_name = base.id.as_str();
                    if base_name == self.prob_name && attr.attr.as_str() == "status" {
                        self.outcome = ScanOutcome::StatusChecked;
                        return;
                    }
                    if attr.attr.as_str() == "value"
                        && (base_name == self.prob_name || self.owned_vars.contains(base_name))
                    {
                        self.outcome = ScanOutcome::ValueConsumed;
                        return;
                    }
                }
                visitor::walk_expr(self, expr);
            }
            _ => visitor::walk_expr(self, expr),
        }
    }
}

fn stmt_resolves_problem(stmt: &Stmt, prob_name: &str) -> bool {
    let Stmt::Expr(expr_stmt) = stmt else {
        return false;
    };
    let Expr::Call(call) = expr_stmt.value.as_ref() else {
        return false;
    };
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return false;
    };
    attr.attr.as_str() == "solve"
        && matches!(attr.value.as_ref(), Expr::Name(n) if n.id.as_str() == prob_name)
}

fn is_control_flow_boundary(stmt: &Stmt) -> bool {
    matches!(
        stmt,
        Stmt::If(_)
            | Stmt::For(_)
            | Stmt::While(_)
            | Stmt::Try(_)
            | Stmt::Match(_)
            | Stmt::With(_)
            | Stmt::Return(_)
            | Stmt::Raise(_)
            | Stmt::Break(_)
            | Stmt::Continue(_)
    )
}

fn build_status_check_fix(checker: &Checker<'_>, stmt: &Stmt, prob_name: &str) -> Option<Fix> {
    let source = checker.source();
    if checker.indexer().in_multi_statement_line(stmt, source) {
        return None;
    }
    let locator = checker.locator();
    let start_line = locator.line_index(stmt.start());
    let line_start = locator.line_start(start_line, source);
    let prefix = &source[line_start.to_usize()..stmt.start().to_usize()];
    if !prefix.bytes().all(|b| b == b' ' || b == b'\t') {
        return None;
    }

    let end_line = locator.line_index(stmt.end());
    let line_end = locator.line_end(end_line, source);
    let ends_with_nl = source[..line_end.to_usize()].ends_with('\n');
    let guard = if ends_with_nl {
        format!(
            "{prefix}if {prob_name}.status not in (\"optimal\", \"optimal_inaccurate\"):\n{prefix}    raise RuntimeError(f\"CVXPY solve finished with status: {{{prob_name}.status}}\")\n"
        )
    } else {
        format!(
            "\n{prefix}if {prob_name}.status not in (\"optimal\", \"optimal_inaccurate\"):\n{prefix}    raise RuntimeError(f\"CVXPY solve finished with status: {{{prob_name}.status}}\")"
        )
    };
    Some(Fix::unsafe_edit(Edit::insertion(guard, line_end)))
}
