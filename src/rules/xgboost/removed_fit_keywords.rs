use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "xgboost/removed-fit-keywords",
    name: "removed-fit-keywords",
    pack: Pack::Xgboost,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Move removed XGBoost fit options to the estimator constructor.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::super::{
        append_option, estimator_evidence, expected_failure, is_xgb_estimator_call,
        is_xgboost_symbol, legacy_branch,
    };
    use super::RULE;
    use crate::checker::Checker;
    use crate::diagnostic::IMPORT_ALIAS_ISOLATION_GROUP;
    use crate::edits::remove_keyword_argument;
    use crate::types::unique_reaching_call;
    use ruff_diagnostics::{Fix, IsolationLevel};
    use ruff_python_ast::{ArgOrKeyword, Expr, ExprCall, Keyword};
    use ruff_text_size::Ranged;

    pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, model: &'a Expr) {
        let removed = call.arguments.keywords.iter().filter(|kw| {
            matches!(
                kw.arg.as_deref(),
                Some("early_stopping_rounds" | "eval_metric" | "callbacks")
            )
        });
        let mut removed = removed.peekable();
        if removed.peek().is_none() {
            return;
        }
        if !checker.targets_since("xgboost", &[2, 1, 0])
            || (!checker
                .semantic()
                .current_expressions()
                .any(Expr::is_lambda_expr)
                && expected_failure(checker, call, "TypeError"))
            || legacy_branch(checker, call, &["2.1", "2.1.0"])
        {
            return;
        }
        let Some(ctor) = checker
            .facts()
            .and_then(|facts| unique_reaching_call(facts, model))
        else {
            return;
        };
        if !is_xgb_estimator_call(checker, ctor) {
            return;
        }
        let Some(evidence) = estimator_evidence(checker, model) else {
            return;
        };
        let unsupported_rf_options = (is_xgboost_symbol(checker, &ctor.func, "XGBRFClassifier")
            || is_xgboost_symbol(checker, &ctor.func, "XGBRFRegressor"))
            && (call.arguments.find_keyword("callbacks").is_some()
                || call
                    .arguments
                    .find_keyword("early_stopping_rounds")
                    .is_some());
        let message = if unsupported_rf_options {
            "XGBoost random forest estimators do not support callbacks or early_stopping_rounds. Remove those options or use a boosting estimator. Set eval_metric in the constructor."
        } else {
            "XGBoost 2.1 removed eval_metric, early_stopping_rounds and callbacks from estimator fit. Set them in the constructor or with set_params and pass eval_set to fit."
        };
        let mut diagnostic = checker.diagnostic(&RULE, call.range(), message);
        diagnostic.evidence.push(evidence);
        // A named model may be fitted multiple times with different options.
        if model.is_call_expr() && !unsupported_rf_options {
            diagnostic.fix = move_keywords(checker, call, ctor, removed);
        }
        checker.emit(diagnostic);
    }

    fn move_keywords<'a>(
        checker: &Checker<'_>,
        call: &ExprCall,
        ctor: &ExprCall,
        keywords: impl Iterator<Item = &'a Keyword>,
    ) -> Option<Fix> {
        if [ctor, call].iter().any(|c| {
            c.arguments
                .iter_source_order()
                .any(ArgOrKeyword::is_variadic)
        }) {
            return None;
        }
        let mut options = Vec::new();
        let mut deletions = Vec::new();
        for kw in keywords {
            if ctor.arguments.find_keyword(kw.arg.as_deref()?).is_some() {
                return None;
            }
            let delete =
                remove_keyword_argument(&call.arguments, kw, checker.tokens(), checker.source())?;
            if deletions
                .last()
                .is_some_and(|last: &ruff_diagnostics::Edit| last.end() > delete.start())
            {
                return None;
            }
            options.push(checker.slice(kw));
            deletions.push(delete);
        }
        let insert = append_option(checker, ctor, &options.join(", "))?;
        Some(
            Fix::unsafe_edits(insert, deletions)
                .isolate(IsolationLevel::Group(IMPORT_ALIAS_ISOLATION_GROUP)),
        )
    }
}
