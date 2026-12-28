use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Expr, ExprAttribute, ExprCall};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::optuna::append_keyword_edit;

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

    match (attr.attr.as_str(), call.arguments.args.as_ref()) {
        ("suggest_uniform", [name, low, high]) => {
            let message = format!(
                "suggest_uniform is deprecated since Optuna 3.0 and scheduled for removal in Optuna 6.0. Call suggest_float({}, {}, {}) instead.",
                checker.slice(name),
                checker.slice(low),
                checker.slice(high),
            );
            let rename = Edit::range_replacement("suggest_float".to_string(), attr.attr.range());
            checker.report_with_fix(&RULE, call.range(), message, Fix::safe_edit(rename));
        }
        ("suggest_loguniform", [name, low, high]) => {
            let message = format!(
                "suggest_loguniform is deprecated since Optuna 3.0 and scheduled for removal in Optuna 6.0. Call suggest_float({}, {}, {}, log=True) instead.",
                checker.slice(name),
                checker.slice(low),
                checker.slice(high),
            );
            if let Some(append) = append_keyword_edit(checker, &call.arguments, "log=True") {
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
            if let Some(step_edit) = insert_step_keyword(checker, high, q) {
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
    Some(Edit::insertion("step=".to_string(), target.start()))
}
