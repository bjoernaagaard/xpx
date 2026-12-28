use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Arguments, Expr, ExprCall, Keyword};
use ruff_text_size::{Ranged, TextRange};

use super::has_unpacked_keywords;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/minimize-ignored-keyword",
    name: "minimize-ignored-keyword",
    pack: Pack::Pymoo,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass the stopping rule and the seed to minimize under the names that it reads.",
};

/// Check a call of `pymoo.optimize.minimize`.
pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let arguments = &call.arguments;
    let has_one_stopping_rule = !can_pass_termination(arguments)
        && count_keywords(arguments, |name| stopping_criterion(name).is_some()) == 1;
    let has_one_seed = count_keywords(arguments, is_seed) == 1;
    for keyword in &arguments.keywords {
        let Some(name) = &keyword.arg else {
            continue;
        };
        if let Some(criterion) = stopping_criterion(name) {
            let such_as = if has_one_stopping_rule {
                "as in"
            } else {
                "such as"
            };
            let message = format!(
                "minimize does not read {name}. It stores the value on the algorithm and stops by \
                 the default termination, so a run given n_gen=7 went on for 1,000 generations. \
                 Pass the stopping rule as termination, {such_as} termination=(\"n_gen\", 7)."
            );
            let fix = if has_one_stopping_rule {
                as_termination(checker, keyword, criterion)
            } else {
                None
            };
            checker.report_full(&RULE, RULE.severity, keyword.range(), message, fix);
        } else if is_seed(name) && arguments.find_keyword("seed").is_none() {
            let message = format!(
                "minimize does not read {name}, and its seed is named seed. Two runs with {name}=1 \
                 returned different fronts, where two runs with seed=1 returned the same front. \
                 Write seed."
            );
            // Two renamed keywords would repeat `seed`, which is a syntax error.
            let fix = has_one_seed.then(|| {
                Fix::unsafe_edit(Edit::range_replacement("seed".to_owned(), name.range()))
            });
            checker.report_full(&RULE, RULE.severity, name.range(), message, fix);
        }
    }
}

/// Map a keyword to the termination name that stops the run where the keyword says.
fn stopping_criterion(keyword: &str) -> Option<&'static str> {
    match keyword {
        "n_gen" | "n_max_gen" | "max_gen" | "generations" => Some("n_gen"),
        "n_eval" => Some("n_eval"),
        "n_evals" => Some("n_evals"),
        "n_iter" => Some("n_iter"),
        _ => None,
    }
}

fn is_seed(keyword: &str) -> bool {
    matches!(keyword, "random_state" | "random_seed")
}

fn count_keywords(arguments: &Arguments, pred: impl Fn(&str) -> bool) -> usize {
    arguments
        .keywords
        .iter()
        .filter(|keyword| keyword.arg.as_deref().is_some_and(&pred))
        .count()
}

/// Returns `true` if the call passes a termination, or unpacks values that can hold one.
fn can_pass_termination(arguments: &Arguments) -> bool {
    arguments.args.len() > 2
        || arguments.args.iter().any(Expr::is_starred_expr)
        || arguments.find_keyword("termination").is_some()
        || has_unpacked_keywords(arguments)
}

fn as_termination(checker: &Checker<'_>, keyword: &Keyword, criterion: &str) -> Option<Fix> {
    // The text after `=` keeps the parentheses of the value.
    let equal = checker
        .tokens()
        .in_range(keyword.range())
        .iter()
        .find(|token| token.kind() == TokenKind::Equal)?;
    let value = checker
        .slice(TextRange::new(equal.end(), keyword.end()))
        .trim_start();
    Some(Fix::unsafe_edit(Edit::range_replacement(
        format!("termination=(\"{criterion}\", {value})"),
        keyword.range(),
    )))
}
