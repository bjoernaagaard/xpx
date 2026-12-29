use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{
    ExceptHandler, Expr, ExprCall, ExprContext, Identifier, Stmt, StmtImportFrom, token::TokenKind,
};
use ruff_text_size::Ranged;

use super::{argument_text, imported_name};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/removed-in-sklego",
    name: "removed-in-sklego",
    pack: Pack::Sklego,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace removed scikit-lego imports, estimators and arguments.",
};

fn compatibility_block(checker: &Checker<'_>) -> bool {
    checker.semantic().current_statements().any(|stmt| {
        let Stmt::Try(block) = stmt else { return false };
        !block.is_star
            && block.handlers.iter().any(|handler| {
                let ExceptHandler::ExceptHandler(handler) = handler;
                handler.type_.as_deref().is_none_or(|caught| {
                    any_over_expr(caught, |expr| {
                        let name = match expr {
                            Expr::Name(n) => n.id.as_str(),
                            Expr::Attribute(a) => a.attr.as_str(),
                            _ => return false,
                        };
                        [
                            "ImportError",
                            "ModuleNotFoundError",
                            "AttributeError",
                            "TypeError",
                            "Exception",
                        ]
                        .iter()
                        .any(|s| name.contains(s))
                    })
                })
            })
    })
}

pub fn check_import(checker: &mut Checker<'_>, stmt: &Stmt) {
    match stmt {
        Stmt::Import(import) if !compatibility_block(checker) => {
            for alias in &import.names {
                removed_module(checker, &alias.name);
            }
        }
        Stmt::ImportFrom(import) if import.level == 0 && !compatibility_block(checker) => {
            let Some(module) = &import.module else { return };
            removed_module(checker, module);
            if module.as_str() == "sklego.meta.outlier_remover" {
                checker.report_with_fix(&RULE, module.range(), "sklego.meta.outlier_remover was removed in scikit-lego 0.8.0, and the import raises ModuleNotFoundError. OutlierRemover is in sklego.preprocessing.", Fix::unsafe_edit(Edit::range_replacement("sklego.preprocessing".into(), module.range())));
                return;
            }
            for alias in &import.names {
                match (module.as_str(), alias.name.as_str()) {
                    (
                        "sklego.preprocessing" | "sklego.preprocessing.patsytransformer",
                        "PatsyTransformer",
                    ) => {
                        checker.report(&RULE, alias.name.range(), "PatsyTransformer was removed in scikit-lego 0.8.0, and the import raises ImportError. Use FormulaicTransformer, which reads the formula with formulaic, and check the formula, because formulaic is not patsy.");
                    }
                    ("sklego.meta", "OutlierRemover") => move_remover(checker, import, &alias.name),
                    ("sklego.linear_model", "FairClassifier")
                    | ("sklego.meta", "GroupedEstimator") => {
                        rename(checker, alias.name.as_str(), alias.name.range());
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

fn removed_module(checker: &mut Checker<'_>, module: &Identifier) {
    if matches!(
        module.as_str(),
        "sklego.meta.grouped_estimator" | "sklego.preprocessing.patsytransformer"
    ) {
        let message = format!(
            "{module} was removed in scikit-lego 0.8.0, and the import raises ModuleNotFoundError. GroupedPredictor is in sklego.meta, and FormulaicTransformer in sklego.preprocessing replaces PatsyTransformer."
        );
        checker.report(&RULE, module.range(), message);
    }
}

fn move_remover(checker: &mut Checker<'_>, import: &StmtImportFrom, name: &Identifier) {
    let plain = matches!(import.names.as_slice(), [alias] if alias.asname.is_none())
        && !checker
            .tokens()
            .in_range(import.range())
            .iter()
            .any(|t| t.kind() == TokenKind::Lpar);
    let range = if plain { import.range() } else { name.range() };
    let fix = if import.names.len() == 1 {
        import.module.as_ref().map(|module| {
            Fix::unsafe_edit(Edit::range_replacement(
                "sklego.preprocessing".into(),
                module.range(),
            ))
        })
    } else if checker
        .indexer()
        .comment_ranges()
        .intersects(import.range())
    {
        None
    } else {
        // Keep the imports in the same suite, including a one-line if or def.
        let format_alias = |alias: &ruff_python_ast::Alias| match &alias.asname {
            Some(asname) => format!("{} as {asname}", alias.name),
            None => alias.name.to_string(),
        };
        let mut original = Vec::new();
        let mut moved = Vec::new();
        for alias in &import.names {
            if alias.name.as_str() == "OutlierRemover" {
                moved.push(format_alias(alias));
            } else {
                original.push(format_alias(alias));
            }
        }
        let mut text = String::new();
        if !original.is_empty() {
            text.push_str("from sklego.meta import ");
            text.push_str(&original.join(", "));
            text.push_str("; ");
        }
        text.push_str("from sklego.preprocessing import ");
        text.push_str(&moved.join(", "));
        Some(Fix::unsafe_edit(Edit::range_replacement(
            text,
            import.range(),
        )))
    };
    checker.report_full(&RULE, RULE.severity, range, "OutlierRemover left sklego.meta in scikit-lego 0.8.0, and the import raises ImportError. Import it from sklego.preprocessing.", fix);
}

fn rename(checker: &mut Checker<'_>, name: &str, range: ruff_text_size::TextRange) {
    let (replacement, message) = match name {
        "FairClassifier" => (
            "DemographicParityClassifier",
            "FairClassifier was removed in scikit-lego 0.8.0, and the import raises ImportError. It was another name for DemographicParityClassifier, which takes the same arguments.",
        ),
        "GroupedEstimator" => (
            "GroupedPredictor",
            "GroupedEstimator was removed in scikit-lego 0.8.0, and the import raises ImportError. Use GroupedPredictor, or GroupedRegressor and GroupedClassifier.",
        ),
        _ => return,
    };
    checker.report_with_fix(
        &RULE,
        range,
        message,
        Fix::unsafe_edit(Edit::range_replacement(replacement.into(), range)),
    );
}

pub fn check(checker: &mut Checker<'_>, expr: &Expr) {
    match expr {
        Expr::Name(n) if n.ctx == ExprContext::Load => {
            let module = match n.id.as_str() {
                "FairClassifier" => "linear_model",
                "GroupedEstimator" => "meta",
                _ => return,
            };
            if checker.resolves_unambiguously_to_module(expr, "sklego")
                && checker
                    .semantic()
                    .matches_qualified_name(expr, &["sklego", module, n.id.as_str()])
                && !compatibility_block(checker)
            {
                rename(checker, n.id.as_str(), n.range());
            }
        }
        Expr::Call(call)
            if (call.arguments.find_keyword("decay").is_some()
                || call.arguments.find_keyword("give_pandas").is_some())
                && !compatibility_block(checker) =>
        {
            keyword(checker, call);
        }
        _ => {}
    }
}

fn keyword(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    match imported_name(checker, &call.func, "sklego") {
        Some(
            name @ ("load_penguins" | "load_arrests" | "load_chicken" | "load_abalone"
            | "load_heroes" | "load_hearts" | "make_simpleseries"),
        ) => {
            let Some(kw) = args.find_keyword("give_pandas") else {
                return;
            };
            // `as_frame=` was added in scikit-lego 0.5.1 and raises TypeError on older versions.
            // Guard against positional arguments and `**kwargs` colliding with `as_frame`.
            let collision_risk =
                !args.args.is_empty() || args.keywords.iter().any(|k| k.arg.is_none());
            let fix = kw
                .arg
                .as_ref()
                .filter(|_| args.find_keyword("as_frame").is_none())
                .map(|key| {
                    let edit = Edit::range_replacement("as_frame".into(), key.range());
                    if collision_risk {
                        Fix::unsafe_edit(edit)
                    } else {
                        Fix::safe_edit(edit)
                    }
                });
            let message = format!(
                "{name} no longer takes give_pandas= and raises TypeError since scikit-lego 0.6.6. Pass as_frame= instead."
            );
            checker.report_full(
                RULE.since("0.6.6").replacement(&[0, 5, 1]),
                RULE.severity,
                kw.range(),
                message,
                fix,
            );
        }
        Some("DecayEstimator") => {
            let Some(kw) = args.find_keyword("decay") else {
                return;
            };
            if args.find_keyword("decay_func").is_some()
                || args.find_keyword("decay_kwargs").is_some()
            {
                checker.report(
                    RULE.since("0.7"), kw.range(), "DecayEstimator no longer takes decay= and raises TypeError since scikit-lego 0.7.0. Pass the settings of the decay function in decay_kwargs.",
                );
                return;
            }
            let value = argument_text(checker, &kw.value);
            let replacement = format!("decay_kwargs={{\"decay_rate\": {value}}}");
            let message = format!(
                "DecayEstimator no longer takes decay= and raises TypeError since scikit-lego 0.7.0. Pass {replacement}, which gives the same weights to rounding with the default decay_func."
            );
            let fix = (!checker.indexer().comment_ranges().intersects(kw.range()))
                .then(|| Fix::unsafe_edit(Edit::range_replacement(replacement, kw.range())));
            checker.report_full(RULE.since("0.7"), RULE.severity, kw.range(), message, fix);
        }
        _ => {}
    }
}
