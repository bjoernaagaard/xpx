use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-collect-in-loop",
    name: "polars-collect-in-loop",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Collect independent Polars queries together outside the loop.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use ruff_diagnostics::Fix;
    use ruff_python_ast::{Expr, ExprCall, Stmt};
    use ruff_text_size::Ranged;

    use super::RULE;
    use crate::checker::Checker;
    use crate::diagnostic::{Evidence, Fact};
    use crate::edits::{
        ImportTarget, binds_or_suspends, comprehension_clause, expression_edit, in_debug_field,
        resolve_import,
    };
    use crate::types::{ProbeId, expr_matches_probe_with_caller_propagation};

    pub fn check<'a>(checker: &mut Checker<'a>, call: &ExprCall, receiver: &'a Expr) {
        if !checker.in_eager_loop() {
            return;
        }
        let Some(facts) = checker.facts() else { return };
        let provider = facts.provider();
        if provider.member_written("polars.LazyFrame")
            || provider.member_written("polars.LazyFrame.collect")
        {
            return;
        }
        let evidence = expr_matches_probe_with_caller_propagation(
            facts,
            checker.enclosing_function(),
            receiver,
            ProbeId::PolarsLazyFrame,
        );
        if !evidence.matched || provider.method_written(&evidence.matched_fqns, "collect") {
            return;
        }
        let mut diagnostic = checker.diagnostic(&RULE, call.range(),
            "Collect inside a loop can execute a separate query on each iteration. Build the queries first and use collect_all when they are independent.");
        diagnostic
            .evidence
            .push(Evidence::new(receiver.range(), Fact::Type(evidence)));
        diagnostic.fix = batch(checker, call, receiver);
        checker.emit(diagnostic);
    }

    fn batch(checker: &Checker<'_>, call: &ExprCall, receiver: &Expr) -> Option<Fix> {
        if !call.arguments.is_empty()
            || in_debug_field(checker, call.range())
            || checker
                .facts()?
                .provider()
                .member_written("polars.collect_all")
        {
            return None;
        }
        let semantic = checker.semantic();
        let (range, queries) = if let Some(Expr::ListComp(comp)) =
            semantic.current_expression_parent()
            && comp.elt.range() == call.range()
            && comp.generators.iter().all(|generator| !generator.is_async)
        {
            let mut list = checker.slice(comp).to_owned();
            list.replace_range(
                std::ops::Range::<usize>::from(call.range() - comp.start()),
                &format!("({})", checker.slice(receiver)),
            );
            (comp.range(), list)
        } else {
            let Stmt::For(stmt) = semantic.current_statement_parent()? else {
                return None;
            };
            let [Stmt::Expr(body)] = &*stmt.body else {
                return None;
            };
            if body.value.range() != call.range()
                || !stmt.target.is_name_expr()
                || binds_or_suspends(receiver)
            {
                return None;
            }
            let clause = comprehension_clause(checker, stmt)?;
            (
                stmt.range(),
                format!("[({}) {clause}]", checker.slice(receiver)),
            )
        };
        if checker.indexer().comment_ranges().intersects(range) {
            return None;
        }
        let (module, import) = resolve_import(
            checker,
            ImportTarget::Module {
                module: "polars",
                alias: "pl",
            },
            range.start(),
        )?;
        let edit = expression_edit(checker, range, format!("{module}.collect_all({queries})"));
        Some(Fix::unsafe_edits(edit, import.edit).isolate(import.isolation))
    }
}
