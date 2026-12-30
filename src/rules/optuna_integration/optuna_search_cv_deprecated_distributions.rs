use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Expr, ExprCall};
use ruff_python_semantic::Imported;
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::edits::{append_keyword, ensure_from_import};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;
use crate::rules::optuna_integration::integration_member;

pub static RULE: RuleMeta = RuleMeta {
    id: "optuna_integration/optuna-search-cv-deprecated-distributions",
    name: "optuna-search-cv-deprecated-distributions",
    pack: Pack::OptunaIntegration,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace deprecated Optuna distributions inside OptunaSearchCV calls.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, dist_name: &str) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let replacement_class = match dist_name {
        "UniformDistribution" | "LogUniformDistribution" | "DiscreteUniformDistribution" => {
            "FloatDistribution"
        }
        "IntUniformDistribution" | "IntLogUniformDistribution" => "IntDistribution",
        _ => return,
    };

    let inside_search_cv = checker.semantic().current_expressions().skip(1).any(|expr| {
        matches!(
            expr,
            Expr::Call(parent) if integration_member(checker, &parent.func) == Some("OptunaSearchCV")
        )
    });
    if !inside_search_cv {
        return;
    }

    let message = format!(
        "OptunaSearchCV rejects deprecated Optuna distributions ({dist_name}) with ValueError during fit. Replace them with FloatDistribution or IntDistribution."
    );

    if let Some(fix) = build_fix(checker, call, dist_name, replacement_class) {
        checker.report_with_fix(&RULE, call.range(), message, fix);
    } else {
        checker.report(&RULE, call.range(), message);
    }
}

fn build_fix(
    checker: &Checker<'_>,
    call: &ExprCall,
    dist_name: &str,
    replacement_class: &str,
) -> Option<Fix> {
    let extra_edit = match dist_name {
        "UniformDistribution" | "IntUniformDistribution" => None,
        "LogUniformDistribution" | "IntLogUniformDistribution" => {
            if has_keyword_unpacking(&call.arguments)
                || checker
                    .indexer()
                    .comment_ranges()
                    .intersects(call.arguments.range())
            {
                return None;
            }
            Some(append_keyword(checker, &call.arguments, "log=True")?)
        }
        "DiscreteUniformDistribution" => {
            if let Some(q_kw) = call.arguments.find_keyword("q") {
                let arg_ident = q_kw.arg.as_ref()?;
                Some(Edit::range_replacement(
                    "step".to_string(),
                    arg_ident.range(),
                ))
            } else if call.arguments.keywords.is_empty()
                && !call.arguments.args.iter().any(Expr::is_starred_expr)
                && let [_, high, q] = call.arguments.args.as_ref()
            {
                Some(insert_step_keyword(checker, high, q)?)
            } else {
                return None;
            }
        }
        _ => return None,
    };

    let (rename_edit, import_edit) = match call.func.as_ref() {
        Expr::Attribute(attr) => (
            Edit::range_replacement(replacement_class.to_string(), attr.attr.range()),
            None,
        ),
        Expr::Name(_) => {
            if !can_use_distribution_name(checker, replacement_class) {
                return None;
            }
            (
                Edit::range_replacement(replacement_class.to_string(), call.func.range()),
                ensure_from_import(checker, "optuna.distributions", replacement_class),
            )
        }
        _ => return None,
    };

    let rest = extra_edit.into_iter().chain(import_edit);
    Some(Fix::unsafe_edits(rename_edit, rest))
}

fn can_use_distribution_name(checker: &Checker<'_>, name: &str) -> bool {
    let Some(bid) = checker.semantic().lookup_symbol(name).binding_id() else {
        return true;
    };
    checker
        .semantic()
        .binding(bid)
        .as_any_import()
        .is_some_and(|imp| imp.qualified_name().segments() == ["optuna", "distributions", name])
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
