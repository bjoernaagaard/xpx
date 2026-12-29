use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/filter-ladder",
    name: "filter-ladder",
    pack: Pack::Pandas,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Chain consecutive filters on the same frame.",
};

#[cfg(feature = "typed")]
pub(crate) use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::edits::binds_or_suspends;
    use crate::rules::pandas::{
        Receiver, assignment_run, direct_frame, emit_typed, has_comment, is_mask, is_name,
        method_call,
    };
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{Expr, Stmt};
    use ruff_text_size::{Ranged, TextRange};

    use std::fmt::Write;

    fn step(stmt: &Stmt) -> Option<(&Expr, &Expr)> {
        let assign = stmt.as_assign_stmt()?;
        let [Expr::Name(target)] = assign.targets.as_slice() else {
            return None;
        };
        let sub = assign.value.as_subscript_expr()?;
        let frame = match &*sub.value {
            Expr::Attribute(a) if a.attr.as_str() == "loc" => &*a.value,
            other => other,
        };
        let mask = &*sub.slice;
        (is_name(frame, &target.id)
            && (is_mask(mask)
                || mask.is_lambda_expr()
                || method_call(mask).is_some_and(|(a, _)| {
                    matches!(a.attr.as_str(), "eq" | "ge" | "gt" | "le" | "lt" | "ne")
                })))
        .then_some((frame, mask))
    }

    pub fn check<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
        let Some((frame, _)) = step(stmt) else {
            return;
        };
        let name = checker.slice(frame);
        let Some(rest) = assignment_run(checker, stmt, |s| {
            step(s).is_some_and(|(f, _)| is_name(f, name))
        }) else {
            return;
        };
        if rest.len() < 2 || !direct_frame(checker, frame) {
            return;
        }
        let Some(proof) = Receiver::infer(checker, frame).filter(Receiver::frame) else {
            return;
        };
        let fix = chain(checker, stmt, name, rest);
        emit_typed(
            checker,
            &RULE,
            stmt.range(),
            format!(
                "Chain the filters on {name} with .loc instead of reassigning it after each step."
            ),
            proof.evidence,
            fix,
        );
    }

    fn chain(checker: &Checker<'_>, stmt: &Stmt, name: &str, rest: &[Stmt]) -> Option<Fix> {
        let range = TextRange::new(stmt.start(), rest.last()?.end());
        let mut result = format!("{name} = ({name}");
        let mut previous = stmt.start();
        for current in std::iter::once(stmt).chain(rest) {
            let (_, mask) = step(current)?;
            if binds_or_suspends(mask)
                || has_comment(checker, current.range())
                || checker
                    .indexer()
                    .in_multi_statement_line(current, checker.source())
            {
                return None;
            }
            // Keep trailing comments and blank lines inside the new parentheses.
            if previous != current.start() {
                result.push_str(checker.slice(TextRange::new(previous, current.start())));
                result.push_str(checker.stylist().indentation().as_str());
            }
            previous = current.end();
            let source = checker.slice(mask);
            if mask.is_lambda_expr() {
                write!(result, ".loc[{source}]").ok()?;
            } else {
                write!(result, ".loc[lambda {name}: ({source})]").ok()?;
            }
        }
        result.push(')');
        Some(Fix::unsafe_edit(Edit::range_replacement(result, range)))
    }
}
