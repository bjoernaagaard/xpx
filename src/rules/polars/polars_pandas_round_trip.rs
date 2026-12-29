use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-pandas-round-trip",
    name: "polars-pandas-round-trip",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid converting a frame to pandas and immediately back to Polars.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::super::frames::{frame_diagnostic, method, replace_call};
    use super::RULE;
    use crate::checker::Checker;
    use crate::edits::range_in_parent;
    use crate::types::ProbeId;
    use ruff_python_ast::ExprCall;
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
        let [arg] = call.arguments.args.as_ref() else {
            return;
        };
        let Some((attr, to_pandas)) = method(arg) else {
            return;
        };
        if attr.attr.as_str() != "to_pandas"
            || !to_pandas.arguments.is_empty()
            || !call.arguments.keywords.is_empty()
        {
            return;
        }
        let Some(mut diagnostic) = frame_diagnostic(
            checker,
            &RULE,
            call.range(),
            "A Polars to pandas to Polars round trip converts the data twice. Keep the original frame when no pandas operation is needed.",
            &attr.value,
            ProbeId::PolarsDataFrame,
        ) else {
            return;
        };
        let frame = range_in_parent(checker, &attr.value, attr.into());
        diagnostic.fix = replace_call(checker, call, checker.slice(frame).into());
        checker.emit(diagnostic);
    }
}
