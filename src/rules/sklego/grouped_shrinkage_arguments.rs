use super::argument_text;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{ExprCall, Keyword};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/grouped-shrinkage-arguments",
    name: "grouped-shrinkage-arguments",
    pack: Pack::Sklego,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Check shrinkage arguments on grouped and hierarchical estimators.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    if name == "GroupedClassifier" {
        ignored(checker, call);
        return;
    }
    let args = &call.arguments;
    if args.find_keyword("shrinkage_kwargs").is_some() {
        return;
    }
    let alpha = args.find_keyword("alpha");
    let count = args.find_keyword("min_n_obs");
    if alpha.is_none() && count.is_none() {
        if let Some(mode) = args.find_keyword("shrinkage")
            && let Some(literal) = mode.value.as_string_literal_expr()
            && matches!(literal.value.to_str(), "constant" | "min_n_obs")
            && !args.keywords.iter().any(|kw| kw.arg.is_none())
        {
            let setting = checker.slice(&mode.value);
            let message = format!(
                "shrinkage={setting} needs a setting, and fit raises TypeError \"missing 1 required positional argument\" without it. Pass shrinkage_kwargs={{\"alpha\": ...}} for \"constant\" or shrinkage_kwargs={{\"min_n_obs\": ...}} for \"min_n_obs\"."
            );
            checker.report(&RULE, call.range(), message);
        }
        return;
    }

    for kw in [alpha, count].into_iter().flatten() {
        let Some(key) = kw.arg.as_deref() else {
            continue;
        };
        let value = argument_text(checker, &kw.value);
        let message = format!(
            "{name} no longer takes {key}= as a keyword and raises TypeError since scikit-lego 0.9.2. Pass shrinkage_kwargs={{\"{key}\": {value}}}."
        );
        let fix = wrap(checker, call, kw);
        checker.report_full(RULE.since("0.9.2"), RULE.severity, kw.range(), message, fix);
    }
}

fn ignored(checker: &mut Checker<'_>, call: &ExprCall) {
    for kw in &call.arguments.keywords {
        let Some(key) = kw.arg.as_deref() else {
            continue;
        };
        if matches!(key, "estimator" | "groups" | "use_global_model" | "check_X") {
            continue;
        }
        let fix = if matches!(key, "alpha" | "min_n_obs" | "shrinkage") {
            remove_keyword_argument(&call.arguments, kw, checker.tokens(), checker.source())
                .map(Fix::unsafe_edit)
        } else {
            None
        };
        let message = format!(
            "GroupedClassifier drops {key}= without an error, because its signature ends in **shrinkage_kwargs and never reads it. With shrinkage=\"relative\" the probabilities were bit equal to those without it. Use HierarchicalClassifier, which takes shrinkage=, or remove the keyword."
        );
        checker.report_full(&RULE, RULE.severity, kw.range(), message, fix);
    }
}

fn wrap(checker: &Checker<'_>, call: &ExprCall, kw: &Keyword) -> Option<Fix> {
    let key = kw.arg.as_deref()?;
    if checker.indexer().comment_ranges().intersects(kw.range()) {
        return None;
    }
    let value = argument_text(checker, &kw.value);
    let other = if key == "alpha" { "min_n_obs" } else { "alpha" };
    if let Some(second) = call.arguments.find_keyword(other) {
        if second.start() < kw.start() {
            return None;
        }
        let remove =
            remove_keyword_argument(&call.arguments, second, checker.tokens(), checker.source())?;
        let second_value = argument_text(checker, &second.value);
        let replacement =
            format!(r#"shrinkage_kwargs={{"{key}": {value}, "{other}": {second_value}}}"#);
        return Some(Fix::unsafe_edits(
            Edit::range_replacement(replacement, kw.range()),
            [remove],
        ));
    }
    let replacement = format!(r#"shrinkage_kwargs={{"{key}": {value}}}"#);
    Some(Fix::unsafe_edit(Edit::range_replacement(
        replacement,
        kw.range(),
    )))
}
