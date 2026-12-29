use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/frame-column-write",
    name: "frame-column-write",
    pack: Pack::Pandas,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Build columns with assign instead of mutating the input frame.",
};

#[cfg(feature = "typed")]
pub(crate) use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::diagnostic::Evidence;
    use crate::edits::binds_or_suspends;
    use crate::rules::pandas::{
        Receiver, RowSelection, assignment_run, emit_typed, is_identifier, is_name, literal,
        replacement,
    };
    use ruff_diagnostics::Fix;
    use ruff_python_ast::{Expr, Stmt};
    use ruff_text_size::{Ranged, TextRange};

    use std::fmt::Write;
    use ty_python_core::definition::DefinitionKind;

    fn write_column(stmt: &Stmt) -> Option<(&Expr, &str, &Expr)> {
        let assign = stmt.as_assign_stmt()?;
        let [Expr::Subscript(sub)] = assign.targets.as_slice() else {
            return None;
        };
        sub.value.as_name_expr()?;
        Some((&sub.value, literal(&sub.slice)?, &assign.value))
    }

    pub fn check<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
        let Some((frame, _, _)) = write_column(stmt) else {
            return;
        };
        let name = checker.slice(frame);
        let Some(rest) = assignment_run(checker, stmt, |s| {
            write_column(s).is_some_and(|(f, _, _)| is_name(f, name))
        }) else {
            return;
        };
        let module = checker.semantic().current_statement_parent().is_none();
        if module && rest.len() < 2 {
            return;
        }
        let Some(evidence) = frame_evidence(checker, frame, module) else {
            return;
        };
        let message = if module {
            format!("Add these columns in one {name}.assign(...) call.")
        } else {
            format!(
                "Writing to {name} changes the caller's frame. Return a new frame with assign instead."
            )
        };
        emit_typed(
            checker,
            &RULE,
            stmt.range(),
            message,
            evidence,
            assign(checker, name, stmt, rest),
        );
    }

    fn frame_evidence<'a>(
        checker: &Checker<'a>,
        mut frame: &'a Expr,
        module: bool,
    ) -> Option<Evidence> {
        let facts = checker.facts()?;
        // The fallback stub cannot type arbitrary masks. Follow only direct
        // selections, not calls that might have returned some other object.
        for _ in 0..16 {
            let defs = facts.local_definitions(frame.as_name_expr()?)?;
            let [def] = defs.as_slice() else {
                return None;
            };
            if !module
                && !matches!(
                    def.kind(facts.provider().db()),
                    DefinitionKind::Parameter(_)
                )
            {
                return None;
            }
            let proof = Receiver::infer(checker, frame)?;
            if proof.frame() {
                return Some(proof.evidence);
            }
            let selection =
                RowSelection::from_subscript(facts.definition_value(*def)?.as_subscript_expr()?)?;
            frame = selection.frame;
        }
        None
    }

    fn assign(checker: &Checker<'_>, name: &str, first: &Stmt, rest: &[Stmt]) -> Option<Fix> {
        let range = TextRange::new(first.start(), rest.last().unwrap_or(first).end());
        let mut result = format!("{name} = {name}.assign(");
        let mut keys = rustc_hash::FxHashSet::default();
        for stmt in std::iter::once(first).chain(rest) {
            let (_, key, value) = write_column(stmt)?;
            if !is_identifier(key)
                || key == "self"
                || !keys.insert(key)
                || binds_or_suspends(value)
                || value.is_starred_expr()
            {
                return None;
            }
            if stmt.start() != first.start() {
                result.push_str(", ");
            }
            write!(result, "{key}=lambda {name}: ({})", checker.slice(value)).ok()?;
        }
        result.push(')');
        replacement(checker, range, result)
    }
}
