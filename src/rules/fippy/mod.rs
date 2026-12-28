pub mod conditional_without_sampler;
pub mod importance_on_training_rows;
pub mod loco_missing_set_y_train;
pub mod marginalize_missing_n_samples;
pub mod refit_incompatible_args;
pub mod scalar_loss_function;
pub mod shapley_parallel_n_jobs;

use ruff_diagnostics::Edit;
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Arguments, ExceptHandler, Expr, ExprAttribute, ExprCall, ModModule, Stmt};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &conditional_without_sampler::RULE,
    &importance_on_training_rows::RULE,
    &loco_missing_set_y_train::RULE,
    &marginalize_missing_n_samples::RULE,
    &refit_incompatible_args::RULE,
    &scalar_loss_function::RULE,
    &shapley_parallel_n_jobs::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if is_fippy_explainer_call(checker, call) {
        scalar_loss_function::check(checker, call);
        return;
    }

    if let Expr::Attribute(attr) = call.func.as_ref() {
        let method = attr.attr.as_str();
        match method {
            "shapley" => {
                conditional_without_sampler::check(checker, call, method, &attr.value);
                importance_on_training_rows::check(checker, call);
                loco_missing_set_y_train::check(checker, call, method, &attr.value);
                marginalize_missing_n_samples::check(checker, call);
                refit_incompatible_args::check(checker, call);
                shapley_parallel_n_jobs::check(checker, call);
            }
            "loo" => {
                conditional_without_sampler::check(checker, call, method, &attr.value);
                importance_on_training_rows::check(checker, call);
                loco_missing_set_y_train::check(checker, call, method, &attr.value);
                marginalize_missing_n_samples::check(checker, call);
                refit_incompatible_args::check(checker, call);
            }
            "loco" => {
                importance_on_training_rows::check(checker, call);
                loco_missing_set_y_train::check(checker, call, method, &attr.value);
            }
            "cfi" | "rfi" | "sage" => {
                conditional_without_sampler::check(checker, call, method, &attr.value);
                importance_on_training_rows::check(checker, call);
            }
            "pfi" => {
                importance_on_training_rows::check(checker, call);
            }
            _ => {}
        }
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

pub(crate) fn is_fippy_explainer_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    if !checker.resolves_unambiguously_to_module(&call.func, "fippy") {
        return false;
    }
    checker
        .semantic()
        .resolve_qualified_name(&call.func)
        .is_some_and(|qname| matches!(qname.segments(), ["fippy", .., "Explainer"]))
}

/// Returns the positional argument at `index` unless an earlier starred argument shifts positions.
pub(crate) fn positional_arg(args: &Arguments, index: usize) -> Option<&Expr> {
    if args.args.iter().take(index + 1).any(Expr::is_starred_expr) {
        return None;
    }
    args.args.get(index)
}

pub(crate) fn has_keyword_unpacking(args: &Arguments) -> bool {
    args.keywords.iter().any(|kw| kw.arg.is_none())
}

pub(crate) fn restriction_value(call: &ExprCall) -> Option<&str> {
    let expr = call
        .arguments
        .find_keyword("restriction")
        .map(|kw| &kw.value)
        .or_else(|| positional_arg(&call.arguments, 2))?;
    match expr {
        Expr::StringLiteral(s) => Some(s.value.to_str()),
        _ => None,
    }
}

pub(crate) fn append_keyword(
    checker: &Checker<'_>,
    arguments: &Arguments,
    keyword: &str,
) -> Option<Edit> {
    if matches!(&*arguments.args, [Expr::Generator(generator)] if !generator.parenthesized) {
        return None;
    }
    let range = arguments.range();
    let last = checker
        .tokens()
        .in_range(TextRange::new(range.start(), range.end()))
        .iter()
        .rev()
        .filter(|token| !token.kind().is_trivia())
        .nth(1)?;
    let separator = match last.kind() {
        _ if arguments.is_empty() => "",
        TokenKind::Comma => " ",
        _ => ", ",
    };
    Some(Edit::insertion(format!("{separator}{keyword}"), last.end()))
}

pub(crate) fn set_keyword(
    checker: &Checker<'_>,
    arguments: &Arguments,
    name: &str,
    value: &str,
) -> Option<Edit> {
    match arguments.find_keyword(name) {
        Some(keyword) => Some(Edit::range_replacement(
            value.to_string(),
            keyword.value.range(),
        )),
        None => append_keyword(checker, arguments, &format!("{name}={value}")),
    }
}

/// Statements preceding the current statement within the same function/class/module scope,
/// ordered from earliest to latest.
pub(crate) fn preceding_statements_in_scope<'a>(checker: &Checker<'a>) -> Vec<&'a Stmt> {
    let stack: Vec<&'a Stmt> = checker.semantic().current_statements().collect();
    if stack.is_empty() {
        return Vec::new();
    }
    let scope_idx = stack.iter().enumerate().skip(1).find_map(|(idx, stmt)| {
        matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)).then_some(idx)
    });

    let mut preceding = Vec::new();
    let top_idx = scope_idx.map_or(stack.len() - 1, |idx| idx - 1);
    for idx in (0..=top_idx).rev() {
        let child = stack[idx];
        let parent_block = if idx == top_idx {
            match scope_idx {
                Some(si) => containing_block(stack[si], child),
                None => Some(checker.module_body()),
            }
        } else {
            containing_block(stack[idx + 1], child)
        };
        if let Some(block) = parent_block {
            for stmt in block {
                if std::ptr::eq(stmt, child) {
                    break;
                }
                preceding.push(stmt);
            }
        }
    }
    preceding
}

fn containing_block<'a>(parent: &'a Stmt, child: &'a Stmt) -> Option<&'a [Stmt]> {
    let contains = |block: &[Stmt]| block.iter().any(|stmt| std::ptr::eq(stmt, child));
    match parent {
        Stmt::FunctionDef(f) => contains(&f.body).then_some(&f.body),
        Stmt::ClassDef(c) => contains(&c.body).then_some(&c.body),
        Stmt::If(if_stmt) => {
            if contains(&if_stmt.body) {
                return Some(&if_stmt.body);
            }
            if_stmt
                .elif_else_clauses
                .iter()
                .find_map(|clause| contains(&clause.body).then_some(clause.body.as_slice()))
        }
        Stmt::For(f) => contains(&f.body)
            .then_some(f.body.as_slice())
            .or_else(|| contains(&f.orelse).then_some(f.orelse.as_slice())),
        Stmt::While(w) => contains(&w.body)
            .then_some(w.body.as_slice())
            .or_else(|| contains(&w.orelse).then_some(w.orelse.as_slice())),
        Stmt::With(w) => contains(&w.body).then_some(&w.body),
        Stmt::Try(t) => contains(&t.body)
            .then_some(t.body.as_slice())
            .or_else(|| contains(&t.orelse).then_some(t.orelse.as_slice()))
            .or_else(|| contains(&t.finalbody).then_some(t.finalbody.as_slice()))
            .or_else(|| {
                t.handlers.iter().find_map(|handler| {
                    let ExceptHandler::ExceptHandler(h) = handler;
                    contains(&h.body).then_some(h.body.as_slice())
                })
            }),
        Stmt::Match(m) => m
            .cases
            .iter()
            .find_map(|case| contains(&case.body).then_some(case.body.as_slice())),
        _ => None,
    }
}

pub(crate) enum ExplainerAssignment<'a> {
    Explainer(&'a ExprCall, TextRange),
    Other,
    Unchanged,
}

/// Inspects whether `stmt` assigns directly to `target_name` as a `fippy.Explainer(...)` call
/// or reassigns it to something else.
pub(crate) fn assigned_explainer_call<'a>(
    checker: &Checker<'a>,
    stmt: &'a Stmt,
    target_name: &str,
) -> ExplainerAssignment<'a> {
    let (target_range, value) = match stmt {
        Stmt::Assign(assign)
            if assign.targets.len() == 1
                && matches!(&assign.targets[0], Expr::Name(n) if n.id.as_str() == target_name) =>
        {
            (assign.targets[0].range(), assign.value.as_ref())
        }
        Stmt::AnnAssign(ann) if matches!(ann.target.as_ref(), Expr::Name(n) if n.id.as_str() == target_name) =>
        {
            let Some(val) = ann.value.as_deref() else {
                return ExplainerAssignment::Unchanged;
            };
            (ann.target.range(), val)
        }
        _ => return ExplainerAssignment::Unchanged,
    };
    match value {
        Expr::Call(call) if is_fippy_explainer_call(checker, call) => {
            ExplainerAssignment::Explainer(call, target_range)
        }
        _ => ExplainerAssignment::Other,
    }
}

pub(crate) fn receiver_resolves_to_range(
    checker: &Checker<'_>,
    receiver: &ruff_python_ast::ExprName,
    assign_range: TextRange,
) -> bool {
    checker
        .semantic()
        .resolve_name(receiver)
        .is_some_and(|bid| checker.semantic().binding(bid).range() == assign_range)
}
