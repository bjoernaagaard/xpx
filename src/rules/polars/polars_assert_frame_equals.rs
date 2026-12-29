use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-assert-frame-equals",
    name: "polars-assert-frame-equals",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use assert_frame_equal to compare Polars values and dtypes.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::super::frames::{frame_diagnostic, frame_evidence, has_option};
    use super::RULE;
    use crate::checker::Checker;
    use crate::edits::{ImportTarget, resolve_import};
    use crate::types::ProbeId;
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{Expr, ExprCall, Stmt, StmtAssert};
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall, receiver: &Expr) {
        let Stmt::Assert(stmt) = checker.semantic().current_statement() else {
            return;
        };
        if stmt.test.range() != call.range() || has_option(&call.arguments, &["null_equal"]) {
            return;
        }
        let Some(other) = call.arguments.find_argument_value("other", 0) else {
            return;
        };
        let Some(mut diagnostic) = frame_diagnostic(
            checker,
            &RULE,
            stmt.range(),
            "Polars DataFrame.equals returned True on equal values with Int32 and Int64 columns. Use assert_frame_equal to check dtypes and report the differences.",
            receiver,
            ProbeId::PolarsDataFrame,
        ) else {
            return;
        };
        let Some(evidence) = frame_evidence(checker, other, ProbeId::PolarsDataFrame) else {
            return;
        };
        diagnostic.evidence.push(evidence);
        if call.arguments.len() == 1 && call.arguments.keywords.is_empty() && stmt.msg.is_none() {
            diagnostic.fix = assert_frame_equal(checker, stmt, receiver, other);
        }
        checker.emit(diagnostic);
    }

    fn assert_frame_equal(
        checker: &Checker<'_>,
        stmt: &StmtAssert,
        receiver: &Expr,
        other: &Expr,
    ) -> Option<Fix> {
        if checker.indexer().comment_ranges().intersects(stmt.range()) {
            return None;
        }
        let (function, import) = resolve_import(
            checker,
            ImportTarget::Member {
                module: "polars.testing",
                member: "assert_frame_equal",
            },
            stmt.start(),
        )?;
        let replacement = format!(
            "{function}({}, {})",
            checker.slice(receiver),
            checker.slice(other)
        );
        Some(
            Fix::unsafe_edits(
                Edit::range_replacement(replacement, stmt.range()),
                import.edit,
            )
            .isolate(import.isolation),
        )
    }
}
