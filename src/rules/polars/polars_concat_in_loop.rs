use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-concat-in-loop",
    name: "polars-concat-in-loop",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Concatenate accumulated Polars frames once outside the loop.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::super::frames::frame_diagnostic;
    use super::RULE;
    use crate::checker::Checker;
    use crate::edits::{binds_or_suspends, comprehension_clause};
    use crate::types::ProbeId;
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{
        Expr, ExprCall, Stmt, StmtFor,
        helpers::any_over_expr,
        traversal::{self, EnclosingSuite},
    };
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
        let semantic = checker.semantic();
        let Stmt::Assign(assign) = semantic.current_statement() else {
            return;
        };
        let [Expr::Name(target)] = assign.targets.as_slice() else {
            return;
        };
        let Some(Expr::List(items)) = call.arguments.args.first() else {
            return;
        };
        let [Expr::Name(first), piece] = items.elts.as_slice() else {
            return;
        };
        if first.id != target.id || assign.value.range() != call.range() {
            return;
        }
        let (loop_stmt, suite) = {
            let mut ancestors = semantic.current_statements().skip(1);
            let Some(loop_stmt) =
                ancestors.find(|stmt| matches!(stmt, Stmt::For(_) | Stmt::While(_)))
            else {
                return;
            };
            let suite = match ancestors.next() {
                Some(parent) => traversal::suite(loop_stmt, parent),
                None => EnclosingSuite::new(checker.module_body(), loop_stmt.into()),
            };
            (loop_stmt, suite)
        };
        let Some(Stmt::Assign(init)) = suite.and_then(|block| block.previous_sibling()) else {
            return;
        };
        if !matches!(init.targets.as_slice(), [Expr::Name(name)] if name.id == target.id) {
            return;
        }
        let Some(mut diagnostic) = frame_diagnostic(
            checker,
            &RULE,
            assign.range(),
            "Concatenating into the same frame on every iteration repeatedly grows the result. Collect the pieces and concatenate once.",
            &init.value,
            ProbeId::PolarsFrame,
        ) else {
            return;
        };
        if let Stmt::For(stmt) = loop_stmt {
            diagnostic.fix = concatenate_once(checker, stmt, call, piece, &target.id);
        }
        checker.emit(diagnostic);
    }

    fn concatenate_once(
        checker: &Checker<'_>,
        stmt: &StmtFor,
        call: &ExprCall,
        piece: &Expr,
        name: &str,
    ) -> Option<Fix> {
        let [Stmt::Assign(_)] = stmt.body.as_slice() else {
            return None;
        };
        let item = stmt.target.as_name_expr()?;
        if item.id == name
            || piece.is_starred_expr()
            || binds_or_suspends(piece)
            || any_over_expr(piece, |e| e.as_name_expr().is_some_and(|n| n.id == name))
            || checker.indexer().comment_ranges().intersects(stmt.range())
            || call.arguments.args.len() != 1
            || !call.arguments.keywords.iter().all(|kw| {
                kw.arg.as_ref().is_some_and(|a| a == "rechunk")
                    && kw.value.is_boolean_literal_expr()
            })
        {
            return None;
        }
        let clause = comprehension_clause(checker, stmt)?;
        let mut concat = checker.slice(call).to_owned();
        concat.replace_range(
            std::ops::Range::<usize>::from(piece.range() - call.start()),
            &format!("*({} {clause})", checker.slice(piece)),
        );
        Some(Fix::unsafe_edit(Edit::range_replacement(
            format!("{name} = {concat}"),
            stmt.range(),
        )))
    }
}
