use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "lightgbm/removed-training-keyword",
    name: "removed-training-keyword",
    pack: Pack::Lightgbm,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Migrate removed LightGBM training and estimator fit keywords.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::super::{is_lightgbm_symbol, targets_api, training_evidence};
    use super::RULE;
    use crate::checker::Checker;
    use crate::edits::remove_keyword_argument;
    use ruff_diagnostics::Fix;
    use ruff_python_ast::{Expr, ExprCall, Keyword, Stmt};
    use ruff_text_size::Ranged;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Removed {
        NativeDefault,
        TrainingOption,
        EvaluationHistory,
        EstimatorOption,
        DatasetOption,
        EstimatorDefault,
    }

    impl Removed {
        fn message(self) -> &'static str {
            match self {
                Self::NativeDefault => {
                    "LightGBM 4.0 removed this keyword from train() and cv(). Omit fobj=None or verbose_eval=False on the current API."
                }
                Self::TrainingOption => {
                    "LightGBM 4.0 removed the $KEY keyword from train() and cv(). Use callbacks for early stopping or logging, and params[\"objective\"] for a custom objective."
                }
                Self::EvaluationHistory => {
                    "LightGBM 4.0 removed evals_result from train(). Pass record_evaluation(evals_result) in callbacks."
                }
                Self::EstimatorOption => {
                    "LightGBM 4.0 removed $KEY from estimator fit(). Use early_stopping(...) with validation data or log_evaluation(...) in callbacks as needed."
                }
                Self::DatasetOption => {
                    "LightGBM 4.6 removed the $KEY keyword from train() and cv(). Set it when constructing the Dataset."
                }
                Self::EstimatorDefault => {
                    "LightGBM 4.0 removed verbose from estimator fit(). Omit verbose=False to keep evaluation logging off."
                }
            }
        }
    }

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
        let fit = matches!(&*call.func, Expr::Attribute(method) if method.attr.as_str() == "fit");
        // Each default has its own keyword span. Other variants report the call once.
        let mut reported = Vec::new();
        for kw in &call.arguments.keywords {
            let Some(key) = kw.arg.as_deref() else {
                continue;
            };
            let Some(removed) = classify(checker, call, kw, key, fit) else {
                continue;
            };
            let minor = if removed == Removed::DatasetOption {
                6
            } else {
                0
            };
            if reported.contains(&removed)
                || !targets_api(checker, call, minor)
                || expected_type_error(checker, call, key)
            {
                continue;
            }
            let Some(evidence) = training_evidence(checker, call) else {
                return;
            };
            let noop = matches!(removed, Removed::NativeDefault | Removed::EstimatorDefault);
            let range = if noop {
                kw.range()
            } else {
                reported.push(removed);
                call.range()
            };
            let mut diagnostic =
                checker.diagnostic(&RULE, range, removed.message().replace("$KEY", key));
            diagnostic.evidence.push(evidence);
            let remove = |argument| {
                remove_keyword_argument(
                    &call.arguments,
                    argument,
                    checker.tokens(),
                    checker.source(),
                )
            };
            if noop {
                diagnostic.fix = remove(kw).map(Fix::unsafe_edit);
            } else if removed == Removed::DatasetOption
                && let Some(first) = remove(kw)
            {
                let other = if key == "feature_name" {
                    "categorical_feature"
                } else {
                    "feature_name"
                };
                let second = call
                    .arguments
                    .find_keyword(other)
                    .filter(|_| !expected_type_error(checker, call, other))
                    .and_then(remove)
                    .filter(|edit| edit.start() >= first.end());
                diagnostic.fix = Some(Fix::unsafe_edits(first, second));
            }
            checker.emit(diagnostic);
        }
    }

    fn classify(
        checker: &Checker<'_>,
        call: &ExprCall,
        kw: &Keyword,
        key: &str,
        fit: bool,
    ) -> Option<Removed> {
        let removable = || !checker.indexer().comment_ranges().intersects(kw.range());
        let off = || kw.value.as_boolean_literal_expr().is_some_and(|b| !b.value);
        Some(match (fit, key) {
            (false, "fobj") if kw.value.is_none_literal_expr() && removable() => {
                Removed::NativeDefault
            }
            (false, "verbose_eval") if off() && removable() => Removed::NativeDefault,
            (false, "early_stopping_rounds" | "verbose_eval" | "fobj") => Removed::TrainingOption,
            (false, "evals_result") if is_lightgbm_symbol(checker, &call.func, "train") => {
                Removed::EvaluationHistory
            }
            (true, "verbose") if off() && removable() => Removed::EstimatorDefault,
            (true, "early_stopping_rounds" | "verbose") => Removed::EstimatorOption,
            (false, "feature_name" | "categorical_feature") => Removed::DatasetOption,
            _ => return None,
        })
    }

    fn expected_type_error(checker: &Checker<'_>, call: &ExprCall, key: &str) -> bool {
        checker.semantic().current_statements().any(|stmt| {
            let Stmt::With(with) = stmt else { return false };
            with.body
                .iter()
                .any(|stmt| stmt.range().contains_range(call.range()))
                && with.items.iter().any(|item| {
                    let Expr::Call(ctx) = &item.context_expr else {
                        return false;
                    };
                    let Some(error) = ctx.arguments.find_positional(0) else {
                        return false;
                    };
                    if !checker.semantic().match_builtin_expr(error, "TypeError") {
                        return false;
                    }
                    let pattern = if checker.resolves_unambiguously_to_module(&ctx.func, "pytest")
                        && checker
                            .semantic()
                            .matches_qualified_name(&ctx.func, &["pytest", "raises"])
                    {
                        ctx.arguments.find_keyword("match").map(|kw| &kw.value)
                    } else if let Expr::Attribute(method) = &*ctx.func {
                        match method.attr.as_str() {
                            "assertRaises" => None,
                            "assertRaisesRegex" => ctx.arguments.find_positional(1),
                            _ => return false,
                        }
                    } else {
                        return false;
                    };
                    pattern.is_none_or(|expr| matches_keyword(checker, expr, key))
                })
        })
    }

    fn matches_keyword(checker: &Checker<'_>, expr: &Expr, key: &str) -> bool {
        use regex::Regex;
        use std::sync::LazyLock;
        static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r"^(?:\.\*)?",
                r"(?:(?:(?:got an |an )?unexpected keyword(?: argument)?|keyword argument)(?: ?\.\*| )?)?",
                r"(?:\\?'?(?<key>[a-z_]+)\\?'?)?(?:\.\*)?$",
            )).expect("static keyword exception pattern must compile")
        });
        let value = match expr {
            Expr::Call(c)
                if checker.resolves_unambiguously_to_module(&c.func, "re")
                    && checker
                        .semantic()
                        .matches_qualified_name(&c.func, &["re", "compile"]) =>
            {
                c.arguments.find_positional(0)
            }
            _ => Some(expr),
        };
        let Some(Expr::StringLiteral(s)) = value else {
            return false;
        };
        let text = s.value.to_str();
        PATTERN.captures(text).is_some_and(|caps| {
            caps.name("key")
                .map_or_else(|| text.contains("keyword"), |name| name.as_str() == key)
        })
    }
}
