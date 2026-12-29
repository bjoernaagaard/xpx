use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "xgboost/dmatrix-rebuilt-for-predict",
    name: "dmatrix-rebuilt-for-predict",
    pack: Pack::Xgboost,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid building a DMatrix for every prediction batch.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::super::{booster_evidence, in_body, is_xgboost_symbol};
    use super::RULE;
    use crate::checker::Checker;
    use crate::types::unique_reaching_call;
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{Expr, ExprCall, Stmt};
    use ruff_text_size::Ranged;

    pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, model: &'a Expr) {
        let [Expr::Call(matrix)] = call.arguments.args.as_slice() else {
            return;
        };
        let [batch @ Expr::Name(name)] = matrix.arguments.args.as_slice() else {
            return;
        };
        if !call.arguments.keywords.is_empty()
            || !matrix.arguments.keywords.is_empty()
            || !is_xgboost_symbol(checker, &matrix.func, "DMatrix")
            || !bound_by_loop(checker, call, name)
        {
            return;
        }
        // Loading or updating a model does not remove the per-batch conversion.
        let Some(origin) = checker
            .facts()
            .and_then(|facts| unique_reaching_call(facts, model))
        else {
            return;
        };
        if !(is_xgboost_symbol(checker, &origin.func, "train")
            || is_xgboost_symbol(checker, &origin.func, "Booster"))
            || linear_booster(checker, origin)
        {
            return;
        }
        let Some(evidence) = booster_evidence(checker, model) else {
            return;
        };
        let (model, batch) = (checker.slice(model), checker.slice(batch));
        let message = format!(
            "XGBoost builds a DMatrix for each batch in this loop. For tree boosters and supported inputs on a compatible device, use {model}.inplace_predict({batch}) to avoid that conversion."
        );
        let mut diagnostic = checker.diagnostic(&RULE, call.range(), message);
        diagnostic.evidence.push(evidence);
        if !checker.indexer().comment_ranges().intersects(call.range()) {
            diagnostic.fix = Some(Fix::unsafe_edit(Edit::range_replacement(
                format!("{model}.inplace_predict({batch})"),
                call.range(),
            )));
        }
        checker.emit(diagnostic);
    }

    fn bound_by_loop(
        checker: &Checker<'_>,
        call: &ExprCall,
        batch: &ruff_python_ast::ExprName,
    ) -> bool {
        let Some(Stmt::For(loop_stmt)) = checker.semantic().current_statements().find(|stmt| {
            matches!(
                stmt,
                Stmt::For(_) | Stmt::FunctionDef(_) | Stmt::ClassDef(_)
            )
        }) else {
            return false;
        };
        if !in_body(&loop_stmt.body, call) || !loop_stmt.target.is_name_expr() {
            return false;
        }
        let Some(facts) = checker.facts() else {
            return false;
        };
        let Some(defs) = facts.local_definitions(batch) else {
            return false;
        };
        matches!(defs.as_slice(), [def] if def.focus_range(facts.provider().db(), facts.parsed()).range() == loop_stmt.target.range())
    }

    fn linear_booster(checker: &Checker<'_>, origin: &ExprCall) -> bool {
        let Some(params) = origin.arguments.find_argument_value("params", 0) else {
            return false;
        };
        let dict = match params {
            Expr::Name(name) => checker.facts().and_then(|facts| {
                let defs = facts.local_definitions(name)?;
                let [def] = defs.as_slice() else { return None };
                facts.definition_value(*def)?.as_dict_expr()
            }),
            _ => params.as_dict_expr(),
        };
        dict.and_then(|d| {
            d.items.iter().rev().find(|item| {
                item.key
                    .as_ref()
                    .and_then(Expr::as_string_literal_expr)
                    .is_some_and(|s| s.value.to_str() == "booster")
            })
        })
        .and_then(|item| item.value.as_string_literal_expr())
        .is_some_and(|s| s.value.to_str() == "gblinear")
    }
}
