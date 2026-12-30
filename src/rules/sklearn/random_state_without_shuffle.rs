use super::{imports_module, member};
use crate::checker::Checker;
use crate::edits::{append_keyword, has_comment_or_continuation};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::lists_every_argument;
use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/random-state-without-shuffle",
    name: "random-state-without-shuffle",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Enable shuffling or omit random_state on fold splitters.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    let shuffle = args.find_keyword("shuffle");
    if args
        .find_keyword("random_state")
        .is_none_or(|k| k.value.is_none_literal_expr())
        || shuffle.is_some_and(|k| !matches!(&k.value, Expr::BooleanLiteral(b) if !b.value))
        || !lists_every_argument(args)
    {
        return;
    }
    let Some(name @ ("KFold" | "StratifiedKFold" | "StratifiedGroupKFold" | "GroupKFold")) =
        member(checker, &call.func, "model_selection")
            .or_else(|| member(checker, &call.func, "cross_validation"))
    else {
        return;
    };
    if args.find_keyword("n_splits").is_none()
        && imports_module(checker, "sklearn", "cross_validation")
    {
        return;
    }
    let fix = if shuffle.is_none() && !has_comment_or_continuation(checker, args.range()) {
        append_keyword(checker, args, "shuffle=True").map(Fix::unsafe_edit)
    } else {
        None
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        format!("{name} raises ValueError when random_state is set without shuffling. Pass shuffle=True or drop random_state."),
        fix,
    );
}
