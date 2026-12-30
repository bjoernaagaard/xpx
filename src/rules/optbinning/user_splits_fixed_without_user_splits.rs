use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "optbinning/user-splits-fixed-without-user-splits",
    name: "user-splits-fixed-without-user-splits",
    pack: Pack::Optbinning,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Do not pass user_splits_fixed to optbinning without also providing user_splits.",
};

pub(super) fn accepts(name: &str) -> bool {
    matches!(
        name,
        "OptimalBinning"
            | "ContinuousOptimalBinning"
            | "MulticlassOptimalBinning"
            | "OptimalPWBinning"
            | "ContinuousOptimalPWBinning"
            | "SBOptimalBinning"
    )
}

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    let Some(fixed_kw) = args.find_keyword("user_splits_fixed") else {
        return;
    };
    if fixed_kw.value.is_none_literal_expr() {
        return;
    }
    if args.keywords.iter().any(|kw| kw.arg.is_none()) {
        return;
    }
    if args
        .find_keyword("user_splits")
        .is_some_and(|kw| !kw.value.is_none_literal_expr())
    {
        return;
    }

    let fix = remove_keyword_argument(args, fixed_kw, checker.tokens(), checker.source())
        .map(Fix::unsafe_edit);
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "Passing user_splits_fixed without user_splits raises ValueError (\"user_splits must be provided\") at fit time. Supply user_splits of the same length or omit user_splits_fixed.",
        fix,
    );
}
