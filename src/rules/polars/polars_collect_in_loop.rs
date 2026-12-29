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
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::helpers::any_over_expr;
    use ruff_python_ast::{Expr, ExprCall, Stmt};
    use ruff_python_semantic::{GeneratorKind, ScopeKind};
    use ruff_text_size::Ranged;

    use super::RULE;
    use crate::checker::Checker;
    use crate::diagnostic::{Evidence, Fact};
    use crate::edits::{ImportTarget, resolve_import};
    use crate::types::{ProbeId, TypeProvider};

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall, receiver: &Expr) {
        if matches!(
            checker.semantic().current_scope().kind,
            ScopeKind::Generator {
                kind: GeneratorKind::Generator,
                ..
            }
        ) {
            return;
        }
        let Some(facts) = checker.facts() else { return };
        let evidence = facts
            .provider()
            .matches_probe(receiver, ProbeId::PolarsLazyFrame);
        if !evidence.matched {
            return;
        }
        let mut diagnostic = checker.diagnostic(&RULE, call.range(),
            "Collect inside a loop can execute a separate query on each iteration. Build the queries first and use collect_all when they are independent.");
        diagnostic.evidence.push(Evidence {
            range: receiver.range(),
            fact: Fact::Type(evidence),
        });
        diagnostic.fix = batch(checker, call, receiver);
        checker.emit(diagnostic);
    }

    fn batch(checker: &Checker<'_>, call: &ExprCall, receiver: &Expr) -> Option<Fix> {
        if !call.arguments.is_empty() {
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
            if stmt.is_async
                || !stmt.orelse.is_empty()
                || body.value.range() != call.range()
                || !stmt.target.is_name_expr()
                || [&*stmt.iter, receiver].iter().any(|expr| {
                    any_over_expr(expr, |e| {
                        matches!(e, Expr::Yield(_) | Expr::YieldFrom(_) | Expr::Named(_))
                    })
                })
            {
                return None;
            }
            (
                stmt.range(),
                format!(
                    "[({}) for {} in ({})]",
                    checker.slice(receiver),
                    checker.slice(&*stmt.target),
                    checker.slice(&*stmt.iter)
                ),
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
        let edit = Edit::range_replacement(format!("{module}.collect_all({queries})"), range);
        Some(Fix::unsafe_edits(edit, import.edit).isolate(import.isolation))
    }
}
