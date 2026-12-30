pub mod cache_disabled_in_module;
pub mod configure_in_forward;
pub mod deprecated_field_args;
pub mod deprecated_react_v2;
pub mod deprecated_signature_optimizer;
pub mod deprecated_two_step_adapter;
pub mod direct_forward_call;
pub mod gepa_track_best_outputs_without_stats;
pub mod mipro_v2_invalid_auto;
pub mod single_threaded_eval;
pub mod unbounded_react_iters;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};
use ruff_python_semantic::Imported;

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &cache_disabled_in_module::RULE,
    &configure_in_forward::RULE,
    &deprecated_field_args::RULE,
    &deprecated_react_v2::RULE,
    &deprecated_signature_optimizer::RULE,
    &deprecated_two_step_adapter::RULE,
    &direct_forward_call::RULE,
    &gepa_track_best_outputs_without_stats::RULE,
    &mipro_v2_invalid_auto::RULE,
    &single_threaded_eval::RULE,
    &unbounded_react_iters::RULE,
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
    if let Expr::Attribute(attr) = call.func.as_ref()
        && attr.attr.as_str() == "forward"
    {
        direct_forward_call::check(checker, call, attr);
    }

    let Some(member) = dspy_member(checker, &call.func) else {
        return;
    };
    match member {
        "configure_cache" | "context" => cache_disabled_in_module::check(checker, call, member),
        "configure" => configure_in_forward::check(checker, call),
        "InputField" | "OutputField" => deprecated_field_args::check(checker, call),
        "ReActV2" => deprecated_react_v2::check(checker, call),
        "SignatureOptimizer" => deprecated_signature_optimizer::check(checker, call),
        "TwoStepAdapter" => deprecated_two_step_adapter::check(checker, call),
        "GEPA" => gepa_track_best_outputs_without_stats::check(checker, call),
        "MIPROv2" => mipro_v2_invalid_auto::check(checker, call),
        "Evaluate" => single_threaded_eval::check(checker, call),
        "ReAct" => unbounded_react_iters::check(checker, call),
        _ => {}
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

fn dspy_member<'a, 'ast: 'a>(checker: &Checker<'ast>, expr: &'a Expr) -> Option<&'a str> {
    if !checker.resolves_unambiguously_to_module(expr, "dspy") {
        return None;
    }
    let qname = checker.semantic().resolve_qualified_name(expr)?;
    let segments = qname.segments();
    (segments.first() == Some(&"dspy"))
        .then(|| segments.last().copied())
        .flatten()
}

fn is_inside_dspy_module(checker: &Checker<'_>) -> bool {
    checker.semantic().current_statements().any(|stmt| {
        let Stmt::ClassDef(cls) = stmt else {
            return false;
        };
        cls.bases()
            .iter()
            .any(|base| dspy_member(checker, base) == Some("Module"))
    })
}

fn can_use_dspy_module(checker: &Checker<'_>) -> bool {
    let Some(bid) = checker.semantic().lookup_symbol("dspy").binding_id() else {
        return true;
    };
    let binding = checker.semantic().binding(bid);
    binding
        .as_any_import()
        .is_some_and(|imp| imp.qualified_name().segments() == ["dspy"])
}
