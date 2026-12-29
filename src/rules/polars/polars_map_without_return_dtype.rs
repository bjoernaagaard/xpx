use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-map-without-return-dtype",
    name: "polars-map-without-return-dtype",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Declare return_dtype for Polars expression UDFs.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::rules::arch::has_keyword_unpacking;
    use crate::rules::polars::typed::instances;
    use ruff_python_ast::{Expr, ExprCall};
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall, receiver: &Expr) {
        if call.arguments.args.len() > 1
            || call.arguments.args.iter().any(Expr::is_starred_expr)
            || call.arguments.find_keyword("return_dtype").is_some()
            || has_keyword_unpacking(&call.arguments)
        {
            return;
        }
        let Some(evidence) = instances(checker, receiver, &["Expr"]) else {
            return;
        };
        let mut diagnostic = checker.diagnostic(
            &RULE,
            call.range(),
            "Polars may fail to infer the result type of a Python function. Pass return_dtype to declare the output type before collecting.",
        );
        diagnostic.evidence = evidence;
        checker.emit(diagnostic);
    }
}
