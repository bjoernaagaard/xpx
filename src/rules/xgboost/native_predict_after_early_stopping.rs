use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "xgboost/native-predict-after-early-stopping",
    name: "native-predict-after-early-stopping",
    pack: Pack::Xgboost,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Select the best iteration when predicting with an early-stopped Booster.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::super::{append_option, booster_evidence, is_xgboost_symbol};
    use super::RULE;
    use crate::checker::Checker;
    use crate::edits::{has_continuation_on_range_lines, has_trailing_comma};
    use ruff_diagnostics::Fix;
    use ruff_python_ast::{ArgOrKeyword, Expr, ExprAttribute, ExprCall, Number};
    use ruff_text_size::Ranged;

    pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, method: &'a ExprAttribute) {
        let args = &call.arguments;
        let position = if method.attr.as_str() == "predict" {
            8
        } else {
            1
        };
        if args.find_argument("iteration_range", position).is_some()
            || args.iter_source_order().any(ArgOrKeyword::is_variadic)
        {
            return;
        }
        let Some(facts) = checker.facts() else { return };
        let Some(train) = facts.unchanged_call(&method.value, method.value.range(), |write| {
            matches!(write, Some("load_model" | "update" | "boost"))
        }) else {
            return;
        };
        if !is_xgboost_symbol(checker, &train.func, "train") || !early_stopping(train) {
            return;
        }
        let Some(evidence) = booster_evidence(checker, &method.value) else {
            return;
        };
        let model = checker.slice(&*method.value);
        let mut diagnostic = checker.diagnostic(&RULE, call.range(), format!("Native XGBoost prediction uses all retained rounds after early stopping. To predict at the best round, pass iteration_range=(0, {model}.best_iteration + 1)."));
        diagnostic.evidence.push(evidence);
        if !args.is_empty()
            && !has_trailing_comma(checker, args)
            && !checker.indexer().comment_ranges().intersects(args.range())
            && !has_continuation_on_range_lines(checker, args.range())
        {
            let option = format!("iteration_range=(0, {model}.best_iteration + 1)");
            diagnostic.fix = append_option(checker, call, &option).map(Fix::unsafe_edit);
        }
        checker.emit(diagnostic);
    }

    fn early_stopping(train: &ExprCall) -> bool {
        let args = &train.arguments;
        let Some(rounds) = args.find_keyword("early_stopping_rounds") else {
            return false;
        };
        matches!(&rounds.value, Expr::NumberLiteral(n) if matches!(&n.value, Number::Int(i) if i.as_u64() != Some(0)))
            && !args.iter_source_order().any(ArgOrKeyword::is_variadic)
            && args
                .find_keyword("callbacks")
                .is_none_or(|kw| match &kw.value {
                    Expr::NoneLiteral(_) => true,
                    Expr::List(l) => l.elts.is_empty(),
                    Expr::Tuple(t) => t.elts.is_empty(),
                    _ => false,
                })
    }
}
