use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "optuna/direction-and-directions",
    name: "direction-and-directions",
    pack: Pack::Optuna,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Reject simultaneous single- and multi-objective study directions.",
};

const MESSAGE: &str = "create_study accepts either direction= for single-objective search or directions= for multi-objective search, not both. Passing both raises ValueError(\"Specify only one of `direction` and `directions`.\").";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    let (Some(direction), Some(directions)) = (
        args.find_keyword("direction"),
        args.find_keyword("directions"),
    ) else {
        return;
    };
    if direction.value.is_none_literal_expr() || directions.value.is_none_literal_expr() {
        return;
    }
    let fix = remove_keyword_argument(args, direction, checker.tokens(), checker.source())
        .map(Fix::unsafe_edit);
    checker.report_fact(
        &RULE,
        call.range(),
        MESSAGE,
        fix,
        Evidence::note(
            args.range(),
            "Both direction keywords are supplied; neither is a literal None",
        ),
    );
}
