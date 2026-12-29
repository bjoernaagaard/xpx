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
    use crate::diagnostic::{Evidence, Fact};
    use crate::edits::remove_keyword_argument;
    use regex::RegexBuilder;
    use ruff_diagnostics::Fix;
    use ruff_python_ast::{ArgOrKeyword, Expr, ExprCall, Keyword, Operator, Stmt};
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
            if reported.contains(&removed) || !targets_api(checker, call, minor) {
                continue;
            }
            let Some(evidence) = training_evidence(checker, call) else {
                return;
            };
            if expected_type_error(checker, call, key, &evidence) {
                continue;
            }
            let noop = matches!(removed, Removed::NativeDefault | Removed::EstimatorDefault);
            let range = if noop {
                kw.range()
            } else {
                reported.push(removed);
                call.range()
            };
            let mut diagnostic =
                checker.diagnostic(&RULE, range, removed.message().replace("$KEY", key));
            if noop {
                diagnostic.fix = remove_keyword_argument(
                    &call.arguments,
                    kw,
                    checker.tokens(),
                    checker.source(),
                )
                .map(Fix::unsafe_edit);
            } else if removed == Removed::DatasetOption {
                diagnostic.fix = remove_automatic_metadata(checker, call, &evidence);
            }
            diagnostic.evidence.push(evidence);
            checker.emit(diagnostic);
        }
    }

    // Do not discard explicit metadata, even in a mixed call with one default.
    fn remove_automatic_metadata(
        checker: &Checker<'_>,
        call: &ExprCall,
        evidence: &Evidence,
    ) -> Option<Fix> {
        let mut options = call.arguments.keywords.iter().filter(|kw| {
            matches!(
                kw.arg.as_deref(),
                Some("feature_name" | "categorical_feature")
            )
        });
        let remove = |kw: &Keyword| {
            if kw.value.as_string_literal_expr()?.value.to_str() != "auto"
                || expected_type_error(checker, call, kw.arg.as_deref()?, evidence)
            {
                return None;
            }
            remove_keyword_argument(&call.arguments, kw, checker.tokens(), checker.source())
        };
        let first = remove(options.next()?)?;
        let Some(other) = options.next() else {
            return Some(Fix::unsafe_edit(first));
        };
        let second = remove(other)?;
        (second.start() >= first.end()).then(|| Fix::unsafe_edits(first, [second]))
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

    fn expected_type_error(
        checker: &Checker<'_>,
        call: &ExprCall,
        key: &str,
        evidence: &Evidence,
    ) -> bool {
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
                            "assertRaisesRegex" => {
                                let Some(regex) =
                                    ctx.arguments.find_argument_value("expected_regex", 1)
                                else {
                                    return false;
                                };
                                Some(regex)
                            }
                            _ => return false,
                        }
                    } else {
                        return false;
                    };
                    pattern.is_none_or(|expr| matches_keyword(checker, expr, call, key, evidence))
                })
        })
    }

    fn apply_regex_flags(checker: &Checker<'_>, flags: &Expr, builder: &mut RegexBuilder) -> bool {
        if let Expr::BinOp(binary) = flags
            && binary.op == Operator::BitOr
        {
            return apply_regex_flags(checker, &binary.left, builder)
                && apply_regex_flags(checker, &binary.right, builder);
        }
        if !checker.resolves_unambiguously_to_module(flags, "re") {
            return false;
        }
        let Some(name) = checker.semantic().resolve_qualified_name(flags) else {
            return false;
        };
        match name.segments() {
            ["re", "I" | "IGNORECASE"] => builder.case_insensitive(true),
            ["re", "M" | "MULTILINE"] => builder.multi_line(true),
            ["re", "S" | "DOTALL"] => builder.dot_matches_new_line(true),
            ["re", "X" | "VERBOSE"] => builder.ignore_whitespace(true),
            _ => return false,
        };
        true
    }

    fn matches_keyword(
        checker: &Checker<'_>,
        expr: &Expr,
        call: &ExprCall,
        key: &str,
        evidence: &Evidence,
    ) -> bool {
        let (value, flags) = match expr {
            Expr::Call(c)
                if checker.resolves_unambiguously_to_module(&c.func, "re")
                    && checker
                        .semantic()
                        .matches_qualified_name(&c.func, &["re", "compile"]) =>
            {
                if c.arguments
                    .iter_source_order()
                    .any(ArgOrKeyword::is_variadic)
                {
                    return true;
                }
                (
                    c.arguments.find_argument_value("pattern", 0),
                    c.arguments.find_argument_value("flags", 1),
                )
            }
            _ => (Some(expr), None),
        };
        let Some(Expr::StringLiteral(s)) = value else {
            return false;
        };
        let mut builder = RegexBuilder::new(s.value.to_str());
        // Unknown flags may make this an intentional failure. Leave the test intact.
        if flags.is_some_and(|f| !apply_regex_flags(checker, f, &mut builder)) {
            return true;
        }
        let Ok(pattern) = builder.build() else {
            return false;
        };
        let Fact::Type(ty) = &evidence.fact else {
            return false;
        };
        let function = if let [class] = ty.matched_fqns.as_slice() {
            format!("{}.fit", class.name)
        } else if is_lightgbm_symbol(checker, &call.func, "train") {
            "train".to_owned()
        } else {
            "cv".to_owned()
        };
        pattern.is_match(&format!(
            "{function}() got an unexpected keyword argument '{key}'"
        ))
    }
}
