use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::{append_keyword, has_keyword_unpacking, is_arch_model};

pub static RULE: RuleMeta = RuleMeta {
    id: "arch/fit-output-in-loop",
    name: "fit-output-in-loop",
    pack: Pack::Arch,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Silence `arch` model fits that run inside a loop with `disp=\"off\"`.",
};

const MESSAGE: &str = "fit prints every iteration and a summary on each call, and this one runs in a loop. On arch 9.0.0, 20 fits printed 240 lines. Pass disp=\"off\".";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, receiver: &'a Expr) {
    if !checker.is_rule_enabled(&RULE) || !checker.in_loop() {
        return;
    }
    let arguments = &call.arguments;
    // `disp` is the second parameter of `fit`.
    if arguments.args.len() > 1
        || arguments.args.iter().any(Expr::is_starred_expr)
        || has_keyword_unpacking(arguments)
        || arguments.find_keyword("disp").is_some()
        || !is_arch_model(checker, receiver)
    {
        return;
    }
    let fix = append_keyword(checker, arguments, "disp=\"off\"").map(Fix::unsafe_edit);
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}
