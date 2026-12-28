use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::skfolio::{
    enclosing_block, find_prior_assignment, is_skfolio_optimizer_call, is_train_test_split_call,
    stmt_binds_name,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/skfolio-fit-on-holdout",
    name: "skfolio-fit-on-holdout",
    pack: Pack::Skfolio,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Fit skfolio optimizers on the training split rather than full data later split for holdout.",
};

const MESSAGE: &str =
    "Fit the skfolio optimizer on the training split before using it on the holdout.";

pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some((model_name, fit_call, ctor_inline)) = extract_fit_stmt(stmt) else {
        return;
    };
    let Some(input_arg) = fit_call.arguments.find_argument_value("X", 0) else {
        return;
    };
    let Expr::Name(input_name) = input_arg else {
        return;
    };

    let Some(block) = enclosing_block(checker, stmt) else {
        return;
    };
    let Some(stmt_idx) = block.iter().position(|s| s.range() == stmt.range()) else {
        return;
    };

    let ctor_call = ctor_inline.or_else(|| {
        let rhs = find_prior_assignment(block, stmt_idx, model_name)?;
        let Expr::Call(call) = rhs else {
            return None;
        };
        Some(call)
    });
    let Some(ctor_call) = ctor_call else {
        return;
    };
    if !is_skfolio_optimizer_call(checker, ctor_call) {
        return;
    }

    let Some((split_idx, train_name, test_name)) =
        find_subsequent_split(checker, block, stmt_idx, model_name, input_name.id.as_str())
    else {
        return;
    };

    if !holdout_consumed_before_refit(&block[split_idx + 1..], model_name, test_name) {
        return;
    }

    if split_idx == stmt_idx + 1
        && let Some(fix) = build_reorder_fix(
            checker,
            stmt,
            &block[split_idx],
            input_arg.range(),
            train_name,
        )
    {
        checker.report_with_fix(&RULE, fit_call.range(), MESSAGE, fix);
    } else {
        checker.report(&RULE, fit_call.range(), MESSAGE);
    }
}

fn extract_fit_stmt(stmt: &Stmt) -> Option<(&str, &ExprCall, Option<&ExprCall>)> {
    match stmt {
        Stmt::Expr(expr_stmt) => {
            let Expr::Call(call) = expr_stmt.value.as_ref() else {
                return None;
            };
            let Expr::Attribute(attr) = call.func.as_ref() else {
                return None;
            };
            if attr.attr.as_str() != "fit" {
                return None;
            }
            let Expr::Name(model) = attr.value.as_ref() else {
                return None;
            };
            Some((model.id.as_str(), call, None))
        }
        Stmt::Assign(assign) if assign.targets.len() == 1 => {
            let Expr::Name(model) = &assign.targets[0] else {
                return None;
            };
            let Expr::Call(call) = assign.value.as_ref() else {
                return None;
            };
            let Expr::Attribute(attr) = call.func.as_ref() else {
                return None;
            };
            if attr.attr.as_str() != "fit" {
                return None;
            }
            match attr.value.as_ref() {
                Expr::Call(ctor) => Some((model.id.as_str(), call, Some(ctor))),
                Expr::Name(recv) if recv.id == model.id => Some((model.id.as_str(), call, None)),
                _ => None,
            }
        }
        _ => None,
    }
}

fn find_subsequent_split<'a>(
    checker: &Checker<'a>,
    block: &'a [Stmt],
    fit_idx: usize,
    model_name: &str,
    input_name: &str,
) -> Option<(usize, &'a str, &'a str)> {
    for (offset, stmt) in block[fit_idx + 1..].iter().enumerate() {
        if stmt_refits_model(stmt, model_name) || stmt_binds_name(stmt, model_name) {
            return None;
        }
        if let Some((train, test)) = match_split_of_input(checker, stmt, input_name) {
            return Some((fit_idx + 1 + offset, train, test));
        }
        if stmt_binds_name(stmt, input_name) {
            return None;
        }
    }
    None
}

fn match_split_of_input<'a>(
    checker: &Checker<'a>,
    stmt: &'a Stmt,
    input_name: &str,
) -> Option<(&'a str, &'a str)> {
    let Stmt::Assign(assign) = stmt else {
        return None;
    };
    if assign.targets.len() != 1 {
        return None;
    }
    let elts: &[Expr] = match &assign.targets[0] {
        Expr::Tuple(t) => &t.elts,
        Expr::List(l) => &l.elts,
        _ => return None,
    };
    let [Expr::Name(train), Expr::Name(test)] = elts else {
        return None;
    };
    let Expr::Call(call) = assign.value.as_ref() else {
        return None;
    };
    if !is_train_test_split_call(checker, call) {
        return None;
    }
    let first_arg = call.arguments.args.first()?;
    if matches!(first_arg, Expr::Name(n) if n.id.as_str() == input_name) {
        Some((train.id.as_str(), test.id.as_str()))
    } else {
        None
    }
}

fn holdout_consumed_before_refit(following: &[Stmt], model_name: &str, test_name: &str) -> bool {
    for stmt in following {
        if stmt_refits_model(stmt, model_name) {
            return false;
        }
        let mut finder = HoldoutConsumerFinder {
            model_name,
            test_name,
            found: false,
        };
        finder.visit_stmt(stmt);
        if finder.found {
            return true;
        }
        if stmt_binds_name(stmt, model_name) || stmt_binds_name(stmt, test_name) {
            return false;
        }
    }
    false
}

fn stmt_refits_model(stmt: &Stmt, model_name: &str) -> bool {
    let expr = match stmt {
        Stmt::Expr(e) => e.value.as_ref(),
        Stmt::Assign(a) if a.targets.len() == 1 => a.value.as_ref(),
        _ => return false,
    };
    let Expr::Call(call) = expr else {
        return false;
    };
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return false;
    };
    attr.attr.as_str() == "fit"
        && matches!(attr.value.as_ref(), Expr::Name(n) if n.id.as_str() == model_name)
}

struct HoldoutConsumerFinder<'a> {
    model_name: &'a str,
    test_name: &'a str,
    found: bool,
}

impl<'a> Visitor<'a> for HoldoutConsumerFinder<'_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if self.found || matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            return;
        }
        visitor::walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if self.found || matches!(expr, Expr::Lambda(_)) {
            return;
        }
        if let Expr::Call(call) = expr
            && let Expr::Attribute(attr) = call.func.as_ref()
            && matches!(attr.attr.as_str(), "predict" | "score")
            && matches!(attr.value.as_ref(), Expr::Name(n) if n.id.as_str() == self.model_name)
            && call
                .arguments
                .find_argument_value("X", 0)
                .is_some_and(|arg| matches!(arg, Expr::Name(n) if n.id.as_str() == self.test_name))
        {
            self.found = true;
            return;
        }
        visitor::walk_expr(self, expr);
    }
}

fn build_reorder_fix(
    checker: &Checker<'_>,
    fit_stmt: &Stmt,
    split_stmt: &Stmt,
    input_arg_range: TextRange,
    train_name: &str,
) -> Option<Fix> {
    let source = checker.source();
    let locator = checker.locator();

    let fit_start_line = locator.line_index(fit_stmt.start());
    let fit_line_start = locator.line_start(fit_start_line, source);
    let fit_indent = &source[fit_line_start.to_usize()..fit_stmt.start().to_usize()];
    if !fit_indent.bytes().all(|b| b == b' ' || b == b'\t') {
        return None;
    }

    let split_start_line = locator.line_index(split_stmt.start());
    let split_line_start = locator.line_start(split_start_line, source);
    let split_indent = &source[split_line_start.to_usize()..split_stmt.start().to_usize()];
    if split_indent != fit_indent {
        return None;
    }

    let fit_end_line = locator.line_index(fit_stmt.end());
    let fit_line_end = locator.line_end(fit_end_line, source);
    let split_end_line = locator.line_index(split_stmt.end());
    let split_line_end = locator.line_end(split_end_line, source);
    if fit_line_end > split_line_start
        || checker
            .tokens()
            .in_range(TextRange::new(fit_line_end, split_line_start))
            .iter()
            .any(|t| t.kind() == ruff_python_ast::token::TokenKind::Comment)
    {
        return None;
    }
    let split_text = &source[split_line_start.to_usize()..split_stmt.end().to_usize()];

    if input_arg_range.start() < fit_stmt.start() || input_arg_range.end() > fit_stmt.end() {
        return None;
    }
    let before_arg = &source[fit_line_start.to_usize()..input_arg_range.start().to_usize()];
    let after_arg = &source[input_arg_range.end().to_usize()..fit_stmt.end().to_usize()];
    let fit_trailing = &source[fit_stmt.end().to_usize()..fit_line_end.to_usize()];
    let split_trailing = &source[split_stmt.end().to_usize()..split_line_end.to_usize()];
    let replacement =
        format!("{split_text}{split_trailing}\n{before_arg}{train_name}{after_arg}{fit_trailing}");

    Some(Fix::unsafe_edit(Edit::range_replacement(
        replacement,
        TextRange::new(fit_line_start, split_line_end),
    )))
}
