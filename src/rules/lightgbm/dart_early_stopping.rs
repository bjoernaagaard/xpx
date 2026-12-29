use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "lightgbm/dart-early-stopping",
    name: "dart-early-stopping",
    pack: Pack::Lightgbm,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid ineffective early stopping with LightGBM DART.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::super::{is_lgbm_estimator_call, is_lightgbm_symbol, params, training_evidence};
    use super::RULE;
    use crate::checker::Checker;
    use crate::types::unique_reaching_call;
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{ArgOrKeyword, Expr, ExprCall, Number};
    use ruff_text_size::Ranged;

    const BOOSTING: [&str; 3] = ["boosting", "boosting_type", "boost"];

    pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
        let Some(facts) = checker.facts() else { return };
        let (settings, inline) = if let Expr::Attribute(method) = &*call.func
            && method.attr.as_str() == "fit"
        {
            if !has_callback(checker, call) {
                return;
            }
            let Some(model) = unique_reaching_call(facts, &method.value) else {
                return;
            };
            if !is_lgbm_estimator_call(checker, model)
                || model.arguments.keywords.iter().any(|kw| kw.arg.is_none())
            {
                return;
            }
            let settings =
                BOOSTING.map(|key| model.arguments.find_keyword(key).map(|kw| &kw.value));
            (settings, method.value.is_call_expr())
        } else {
            let Some(settings) = native_settings(checker, call) else {
                return;
            };
            (settings, true)
        };
        let mut dart = settings.into_iter().flatten().filter_map(|value| {
            let literal = value.as_string_literal_expr()?.as_single_part_string()?;
            (literal.value.as_ref() == "dart").then(|| literal.content_range())
        });
        let Some(first) = dart.next() else { return };
        let Some(evidence) = training_evidence(checker, call) else {
            return;
        };
        let mut diagnostic = checker.diagnostic(&RULE, call.range(), "LightGBM cannot stop early in DART mode. For early stopping, use GBDT with validation data and a metric. To keep DART, choose its round count separately.");
        diagnostic.evidence.push(evidence);
        if inline {
            let edit = |range| Edit::range_replacement("gbdt".into(), range);
            diagnostic.fix = Some(Fix::unsafe_edits(edit(first), dart.map(edit)));
        }
        checker.emit(diagnostic);
    }

    fn native_settings<'a>(
        checker: &Checker<'_>,
        call: &'a ExprCall,
    ) -> Option<[Option<&'a Expr>; 3]> {
        if call
            .arguments
            .iter_source_order()
            .any(ArgOrKeyword::is_variadic)
        {
            return None;
        }
        let mut settings = [None; 3];
        let mut stopping = None;
        for item in &params(call)?.items {
            let key = item.key.as_ref()?.as_string_literal_expr()?.value.to_str();
            if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                return None;
            }
            if let Some(index) = BOOSTING.iter().position(|&alias| alias == key) {
                settings[index] = Some(&item.value);
            }
            if matches!(
                key,
                "early_stopping_round"
                    | "early_stopping_rounds"
                    | "early_stopping"
                    | "n_iter_no_change"
            ) {
                stopping = Some(stopping.unwrap_or(true) && positive_rounds(checker, &item.value));
            }
        }
        (stopping == Some(true) || has_callback(checker, call)).then_some(settings)
    }

    fn positive_rounds(checker: &Checker<'_>, value: &Expr) -> bool {
        matches!(value, Expr::NumberLiteral(n) if matches!(&n.value, Number::Int(i) if i.as_u64() != Some(0)))
            && checker.slice(value).bytes().all(|b| b.is_ascii_digit())
    }

    fn has_callback(checker: &Checker<'_>, call: &ExprCall) -> bool {
        let Some(Expr::List(callbacks)) =
            call.arguments.find_keyword("callbacks").map(|kw| &kw.value)
        else {
            return false;
        };
        callbacks.elts.iter().any(|callback| {
            let Expr::Call(stop) = callback else {
                return false;
            };
            is_lightgbm_symbol(checker, &stop.func, "early_stopping")
                && stop
                    .arguments
                    .find_argument_value("stopping_rounds", 0)
                    .is_some_and(|n| positive_rounds(checker, n))
        })
    }
}
