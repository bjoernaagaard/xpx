use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{Expr, ExprCall, ExprContext, Stmt};
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::FxHashSet;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::cvxpy::{is_cvxpy_symbol, unique_local_rhs};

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

    let Some(block) = enclosing_block(checker, stmt) else {
        return;
    };
    let Some(stmt_idx) = block.iter().position(|s| s.range() == stmt.range()) else {
        return;
    };

    let Some(problem_call) =
        find_problem_call(checker, block, stmt_idx, prob_name.id.as_str(), &attr.value)
    else {
        return;
    };

    let owned_vars = collect_owned_variables(checker, block, stmt_idx, problem_call);
    if !has_unchecked_value_consumption(&block[stmt_idx + 1..], prob_name.id.as_str(), &owned_vars)
    {
        return;
    }

    if let Some(fix) = build_status_check_fix(checker, stmt, prob_name.id.as_str()) {
        checker.report_with_fix(&RULE, call.range(), MESSAGE, fix);
    } else {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}

fn enclosing_block<'a>(checker: &Checker<'a>, stmt: &'a Stmt) -> Option<&'a [Stmt]> {
    let target = stmt.range();
    let Some(parent) = checker.semantic().current_statements().nth(1) else {
        return Some(checker.module_body());
    };
    find_child_block(parent, target)
}

fn find_child_block(parent: &Stmt, target: TextRange) -> Option<&[Stmt]> {
    let contains = |body: &[Stmt]| body.iter().any(|s| s.range() == target);
    match parent {
        Stmt::FunctionDef(f) => contains(&f.body).then_some(f.body.as_slice()),
        Stmt::ClassDef(c) => contains(&c.body).then_some(c.body.as_slice()),
        Stmt::With(w) => contains(&w.body).then_some(w.body.as_slice()),
        Stmt::If(s) => {
            if contains(&s.body) {
                return Some(&s.body);
            }
            s.elif_else_clauses
                .iter()
                .find(|c| contains(&c.body))
                .map(|c| c.body.as_slice())
        }
        Stmt::For(s) => {
            if contains(&s.body) {
                Some(&s.body)
            } else if contains(&s.orelse) {
                Some(&s.orelse)
            } else {
                None
            }
        }
        Stmt::While(s) => {
            if contains(&s.body) {
                Some(&s.body)
            } else if contains(&s.orelse) {
                Some(&s.orelse)
            } else {
                None
            }
        }
        Stmt::Try(s) => {
            if contains(&s.body) {
                return Some(&s.body);
            }
            for handler in &s.handlers {
                let ruff_python_ast::ExceptHandler::ExceptHandler(h) = handler;
                if contains(&h.body) {
                    return Some(&h.body);
                }
            }
            if contains(&s.orelse) {
                return Some(&s.orelse);
            }
            contains(&s.finalbody).then_some(s.finalbody.as_slice())
        }
        Stmt::Match(s) => s
            .cases
            .iter()
            .find(|c| contains(&c.body))
            .map(|c| c.body.as_slice()),
        _ => None,
    }
}

fn find_problem_call<'a>(
    checker: &Checker<'a>,
    block: &'a [Stmt],
    stmt_idx: usize,
    prob_name: &str,
    prob_expr: &'a Expr,
) -> Option<&'a ExprCall> {
    if let Some(rhs) = find_prior_assignment(block, stmt_idx, prob_name) {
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

fn find_prior_assignment<'a>(block: &'a [Stmt], before_idx: usize, name: &str) -> Option<&'a Expr> {
    for stmt in block[..before_idx].iter().rev() {
        match stmt {
            Stmt::Assign(assign)
                if assign.targets.len() == 1
                    && matches!(assign.targets[0], Expr::Name(ref n) if n.id.as_str() == name) =>
            {
                return Some(assign.value.as_ref());
            }
            Stmt::AnnAssign(ann) if matches!(ann.target.as_ref(), Expr::Name(n) if n.id.as_str() == name) =>
            {
                return ann.value.as_deref();
            }
            _ if stmt_binds_name(stmt, name) => return None,
            _ => {}
        }
    }
    None
}

fn collect_owned_variables<'a>(
    checker: &Checker<'a>,
    block: &'a [Stmt],
    stmt_idx: usize,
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
        let rhs = find_prior_assignment(block, stmt_idx, name.id.as_str())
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

fn stmt_binds_name(stmt: &Stmt, name: &str) -> bool {
    match stmt {
        Stmt::Assign(a) => a.targets.iter().any(|t| expr_assigns_name(t, name)),
        Stmt::AnnAssign(a) => a.value.is_some() && expr_assigns_name(&a.target, name),
        Stmt::AugAssign(a) => expr_assigns_name(&a.target, name),
        Stmt::Delete(d) => d.targets.iter().any(|t| expr_assigns_name(t, name)),
        _ => false,
    }
}

fn expr_assigns_name(expr: &Expr, name: &str) -> bool {
    match expr {
        Expr::Name(n) => n.id.as_str() == name,
        Expr::Tuple(t) => t.elts.iter().any(|e| expr_assigns_name(e, name)),
        Expr::List(l) => l.elts.iter().any(|e| expr_assigns_name(e, name)),
        Expr::Starred(s) => expr_assigns_name(&s.value, name),
        _ => false,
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
