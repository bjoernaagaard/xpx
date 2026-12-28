use ruff_python_ast::{Expr, StmtRaise, traversal::EnclosingSuite};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/error-message-prefix",
    name: "error-message-prefix",
    pack: Pack::Python,
    severity: Severity::Info,
    fix_safety: FixSafety::None,
    summary: "Start exception messages with searchable text.",
};

const MESSAGE: &str = "This error message starts with a value, so a line copied from a log does not search back to this raise. Start it with fixed words, and put the values after them.";

pub fn check(checker: &mut Checker<'_>, raise: &StmtRaise) {
    let Some(Expr::Call(call)) = raise.exc.as_deref() else {
        return;
    };
    let Some(arg) = call.arguments.args.first() else {
        return;
    };
    let value = match arg {
        Expr::FString(f) => f,
        Expr::Name(n) => {
            let sem = checker.semantic();
            let Some(stmt) = sem
                .resolve_name(n)
                .and_then(|id| sem.binding(id).statement(sem))
            else {
                return;
            };
            let Some((name, Expr::FString(f))) = super::assignment(stmt) else {
                return;
            };
            if n.id != name
                || stmt.start() >= raise.start()
                || super::current_suite(checker)
                    .is_none_or(|suite| EnclosingSuite::new(&suite, stmt.into()).is_none())
            {
                return;
            }
            f
        }
        _ => return,
    };
    if !value.value.is_implicit_concatenated()
        && value
            .value
            .elements()
            .next()
            .is_some_and(ruff_python_ast::InterpolatedStringElement::is_interpolation)
    {
        checker.report(&RULE, value.range(), MESSAGE);
    }
}
