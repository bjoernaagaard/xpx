pub mod conditional_without_sampler;
pub mod importance_on_training_rows;
pub mod loco_missing_set_y_train;
pub mod marginalize_missing_n_samples;
pub mod refit_incompatible_args;
pub mod scalar_loss_function;
pub mod shapley_parallel_n_jobs;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};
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

fn is_fippy_explainer_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    if !checker.resolves_unambiguously_to_module(&call.func, "fippy") {
        return false;
    }
    checker
        .semantic()
        .resolve_qualified_name(&call.func)
        .is_some_and(|qname| matches!(qname.segments(), ["fippy", .., "Explainer"]))
}

fn restriction_value(call: &ExprCall) -> Option<&str> {
    let expr = call.arguments.find_argument_value("restriction", 2)?;
    match expr {
        Expr::StringLiteral(s) => Some(s.value.to_str()),
        _ => None,
    }
}

enum ExplainerAssignment<'a> {
    Explainer(&'a ExprCall, TextRange),
    Other,
    Unchanged,
}

/// Inspects whether `stmt` assigns directly to `target_name` as a `fippy.Explainer(...)` call
/// or reassigns it to something else.
fn assigned_explainer_call<'a>(
    checker: &Checker<'_>,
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

fn receiver_resolves_to_range(
    checker: &Checker<'_>,
    receiver: &ruff_python_ast::ExprName,
    assign_range: TextRange,
) -> bool {
    checker
        .semantic()
        .resolve_name(receiver)
        .is_some_and(|bid| checker.semantic().binding(bid).range() == assign_range)
}
