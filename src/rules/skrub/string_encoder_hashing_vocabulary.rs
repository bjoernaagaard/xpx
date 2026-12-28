use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skrub/string-encoder-hashing-vocabulary",
    name: "string-encoder-hashing-vocabulary",
    pack: Pack::Skrub,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use a vocabulary-aware vectorizer for StringEncoder.",
};

const MESSAGE: &str = "StringEncoder with vectorizer='hashing' does not support a custom vocabulary and raises ValueError at fit time. Use vectorizer='tfidf' or drop vocabulary=.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(vectorizer) = call.arguments.find_keyword("vectorizer") else {
        return;
    };
    if matches!(
        checker.slice(&vectorizer.value),
        "'hashing'" | "\"hashing\""
    ) && super::non_none(call, "vocabulary").is_some()
    {
        let edit = Edit::range_replacement("\"tfidf\"".to_owned(), vectorizer.value.range());
        checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edit(edit));
    }
}
