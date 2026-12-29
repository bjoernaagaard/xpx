use super::member;
use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::{append_keyword, last_identifier};
use crate::rules::pandas::lists_every_argument;
use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/make-scorer-loss-direction",
    name: "make-scorer-loss-direction",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Set greater_is_better=False when scoring a loss.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    if args.find_keyword("greater_is_better").is_some()
        || !lists_every_argument(args)
        || member(checker, &call.func, "metrics") != Some("make_scorer")
        || crate::rules::cvxpy::ambiguous_class_binding(checker, &call.func)
    {
        return;
    }
    let Some(score) = args.find_argument_value("score_func", 0) else {
        return;
    };
    if crate::rules::cvxpy::ambiguous_class_binding(checker, score) {
        return;
    }
    let qualified = checker.semantic().resolve_qualified_name(score);
    let name = qualified
        .as_ref()
        .and_then(|q| q.segments().last().copied())
        .or_else(|| last_identifier(score));
    if name.is_some_and(is_loss) {
        let fix = append_keyword(checker, args, "greater_is_better=False").map(Fix::unsafe_edit);
        let message = "make_scorer maximizes this loss by default. Pass greater_is_better=False to minimize it during cross-validation.";
        checker.report_fact(
            &RULE,
            call.range(),
            message,
            fix,
            Evidence::note(score.range(), "Scoring function name matches a loss"),
        );
    }
}

fn is_loss(name: &str) -> bool {
    matches!(
        name,
        "linex" | "winkler_score" | "mase" | "rmsse" | "mqloss" | "smape" | "wape"
    ) || name.rsplit_once('_').is_some_and(|(stem, suffix)| {
        matches!(suffix, "loss" | "error" | "deviance")
            && !stem.is_empty()
            && stem
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
    })
}
