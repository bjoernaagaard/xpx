use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_python_ast::token::TokenKind;
use ruff_python_semantic::Imported;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/debug-pipeline-default-log",
    name: "debug-pipeline-default-log",
    pack: Pack::Sklego,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "The default debug pipeline callback logs at INFO, which Python usually hides.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(callback) = call.arguments.find_keyword("log_callback") else {
        return;
    };
    if !matches!(checker.slice(&callback.value), "'default'" | "\"default\"") {
        return;
    }
    if checker.semantic().bindings.iter().any(|binding| {
        binding
            .as_any_import()
            .is_some_and(|import| import.qualified_name().segments().first() == Some(&"logging"))
    }) || checker
        .tokens()
        .iter()
        .any(|t| t.kind() == TokenKind::Identifier && checker.slice(t.range()) == "caplog")
    {
        return;
    }
    let callback_fn = r#"lambda output, execution_time, **_: print(f"{type(output[1]).__name__}: {execution_time:.3f}s")"#;
    let edit = Edit::range_replacement(callback_fn.into(), callback.value.range());
    let message = "log_callback=\"default\" logs at level INFO, which Python hides until logging is set up, so the pipeline printed 0 characters. Call logging.basicConfig(level=logging.INFO) first, or pass a callback that prints.";
    checker.report_with_fix(&RULE, callback.range(), message, Fix::unsafe_edit(edit));
}
