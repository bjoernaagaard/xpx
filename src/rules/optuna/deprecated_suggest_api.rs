use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Expr, ExprAttribute, ExprCall};
use ruff_python_semantic::{BindingKind, Imported};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::edits::append_keyword_without_comments;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "optuna/deprecated-suggest-api",
    name: "deprecated-suggest-api",
    pack: Pack::Optuna,
    severity: Severity::Warning,
    fix_safety: FixSafety::Safe,
    summary: "Replace deprecated Optuna `suggest_*uniform` methods with `suggest_float`.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, attr: &'a ExprAttribute) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    if !call.arguments.keywords.is_empty() || call.arguments.args.iter().any(Expr::is_starred_expr)
    {
        return;
    }

    let allow_fix = receiver_may_be_trial(checker, &attr.value);

    match (attr.attr.as_str(), call.arguments.args.as_ref()) {
        ("suggest_uniform", [name, low, high]) => {
            let message = format!(
                "suggest_uniform is deprecated since Optuna 3.0 and scheduled for removal in Optuna 6.0. Call suggest_float({}, {}, {}) instead.",
                checker.slice(name),
                checker.slice(low),
                checker.slice(high),
            );
            if allow_fix {
                let rename =
                    Edit::range_replacement("suggest_float".to_string(), attr.attr.range());
                checker.report_with_fix(&RULE, call.range(), message, Fix::safe_edit(rename));
            } else {
                checker.report(&RULE, call.range(), message);
            }
        }
        ("suggest_loguniform", [name, low, high]) => {
            let message = format!(
                "suggest_loguniform is deprecated since Optuna 3.0 and scheduled for removal in Optuna 6.0. Call suggest_float({}, {}, {}, log=True) instead.",
                checker.slice(name),
                checker.slice(low),
                checker.slice(high),
            );
            if allow_fix
                && let Some(append) =
                    append_keyword_without_comments(checker, &call.arguments, "log=True")
            {
                let rename =
                    Edit::range_replacement("suggest_float".to_string(), attr.attr.range());
                checker.report_with_fix(
                    &RULE,
                    call.range(),
                    message,
                    Fix::safe_edits(rename, [append]),
                );
            } else {
                checker.report(&RULE, call.range(), message);
            }
        }
        ("suggest_discrete_uniform", [name, low, high, q]) => {
            let message = format!(
                "suggest_discrete_uniform is deprecated since Optuna 3.0 and scheduled for removal in Optuna 6.0. Call suggest_float({}, {}, {}, step={}) instead.",
                checker.slice(name),
                checker.slice(low),
                checker.slice(high),
                checker.slice(q),
            );
            if allow_fix && let Some(step_edit) = insert_step_keyword(checker, high, q) {
                let rename =
                    Edit::range_replacement("suggest_float".to_string(), attr.attr.range());
                checker.report_with_fix(
                    &RULE,
                    call.range(),
                    message,
                    Fix::safe_edits(rename, [step_edit]),
                );
            } else {
                checker.report(&RULE, call.range(), message);
            }
        }
        _ => {}
    }
}

fn receiver_may_be_trial<'a>(checker: &Checker<'a>, receiver: &'a Expr) -> bool {
    if is_obviously_non_trial_expr(checker, receiver) {
        return false;
    }
    if let Expr::Name(name) = receiver {
        if let Some(bid) = checker.semantic().resolve_name(name) {
            let binding = checker.semantic().binding(bid);
            if binding
                .as_any_import()
                .is_some_and(|imp| imp.qualified_name().segments().first() != Some(&"optuna"))
            {
                return false;
            }
            if matches!(
                binding.kind,
                BindingKind::ClassDefinition(_) | BindingKind::FunctionDefinition(_)
            ) {
                return false;
            }
        }
        if checker.all_assignments_match(receiver, |rhs| is_obviously_non_trial_expr(checker, rhs))
        {
            return false;
        }
    }
    true
}

fn is_obviously_non_trial_expr(checker: &Checker<'_>, expr: &Expr) -> bool {
    if matches!(
        expr,
        Expr::NumberLiteral(_)
            | Expr::StringLiteral(_)
            | Expr::BytesLiteral(_)
            | Expr::BooleanLiteral(_)
            | Expr::NoneLiteral(_)
            | Expr::EllipsisLiteral(_)
            | Expr::FString(_)
            | Expr::TString(_)
            | Expr::List(_)
            | Expr::Tuple(_)
            | Expr::Set(_)
            | Expr::Dict(_)
            | Expr::ListComp(_)
            | Expr::SetComp(_)
            | Expr::DictComp(_)
            | Expr::Generator(_)
            | Expr::Lambda(_)
    ) {
        return true;
    }
    if let Some(qname) = checker.semantic().resolve_qualified_name(expr)
        && qname.segments().first() != Some(&"optuna")
    {
        return true;
    }
    if let Expr::Call(call) = expr
        && let Some(qname) = checker.semantic().resolve_qualified_name(&call.func)
        && qname.segments().first() != Some(&"optuna")
    {
        return true;
    }
    false
}

fn insert_step_keyword(checker: &Checker<'_>, prev_arg: &Expr, q_arg: &Expr) -> Option<Edit> {
    let between = checker
        .tokens()
        .in_range(TextRange::new(prev_arg.end(), q_arg.end()));
    let comma_idx = between
        .iter()
        .position(|token| token.kind() == TokenKind::Comma)?;
    let target = between[comma_idx + 1..]
        .iter()
        .find(|token| !token.kind().is_trivia())?;
    if q_arg.is_named_expr() && target.start() == q_arg.start() {
        return None;
    }
    Some(Edit::insertion("step=".to_string(), target.start()))
}
