use ruff_diagnostics::{Applicability, Edit, Fix};
use ruff_python_ast::{
    Alias, Expr, ExprCall, ExprDict, Identifier, Keyword, Stmt, StmtImportFrom,
    helpers::contains_effect, token::TokenKind,
};
use ruff_python_semantic::BindingKind;
use ruff_text_size::{Ranged, TextRange};

use super::{compatibility, has_unpacking, import_member, no_penalty, remove, string};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::upgrade::Variant;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/removed-in-sklearn",
    name: "removed-in-sklearn",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Mixed,
    summary: "Replace removed scikit-learn modules, methods and arguments.",
};

const SELECTION: &str = "sklearn.cross_validation, sklearn.grid_search and \
    sklearn.learning_curve were removed. Import from sklearn.model_selection and check for renamed symbols.";
const JOBLIB: &str = "sklearn.externals.joblib was removed. Import joblib directly.";
const SIX: &str =
    "sklearn.externals.six was removed. Use Python 3 names such as io.StringIO or range.";
const BOSTON: &str = "load_boston was removed in 1.2 for ethical reasons. \
    Use fetch_california_housing or fetch_openml(name=\"house_prices\").";
const IMPUTER: &str = "sklearn.preprocessing.Imputer was removed. \
    Use sklearn.impute.SimpleImputer, which has no axis parameter.";
const STOP_WORDS: &str = "sklearn.feature_extraction.stop_words was removed. \
    Import ENGLISH_STOP_WORDS from sklearn.feature_extraction.text.";

fn guarded(checker: &Checker<'_>) -> bool {
    compatibility(
        checker,
        &[
            "ImportError",
            "ModuleNotFoundError",
            "AttributeError",
            "TypeError",
            "ValueError",
            "Exception",
        ],
        true,
    )
}

fn selection(name: &str) -> bool {
    matches!(name, "cross_validation" | "grid_search" | "learning_curve")
}

fn replace(range: TextRange, target: &str, safety: Applicability) -> Fix {
    Fix::applicable_edit(Edit::range_replacement(target.to_owned(), range), safety)
}

pub fn check_import(checker: &mut Checker<'_>, stmt: &Stmt) {
    if guarded(checker) {
        return;
    }
    match stmt {
        Stmt::ImportFrom(import) if import.level == 0 => {
            if let Some(module) = &import.module {
                check_from(checker, import, module);
            }
        }
        Stmt::Import(import) => {
            let mut selection_seen = false;
            let mut six_seen = false;
            for alias in &import.names {
                let module = &alias.name;
                let Some(path) = module.strip_prefix("sklearn.") else {
                    continue;
                };
                if selection(path.split('.').next().unwrap_or_default()) {
                    if !selection_seen {
                        let fix = selection(path).then(|| {
                            replace(
                                module.range(),
                                "sklearn.model_selection",
                                Applicability::Unsafe,
                            )
                        });
                        checker.report_full(&RULE, RULE.severity, import.range(), SELECTION, fix);
                        selection_seen = true;
                    }
                } else if path == "externals.joblib" {
                    if alias.asname.is_some() {
                        checker.report_with_fix(
                            RULE.since("0.23"),
                            module.range(),
                            JOBLIB,
                            replace(module.range(), "joblib", Applicability::Unsafe),
                        );
                    } else if import.names.len() == 1 {
                        checker.report(RULE.since("0.23"), import.range(), JOBLIB);
                    }
                } else if is_six(path) {
                    if !six_seen {
                        checker.report(&RULE, import.range(), SIX);
                        six_seen = true;
                    }
                } else {
                    private_module(checker, module, &[]);
                }
            }
        }
        _ => {}
    }
}

fn is_six(path: &str) -> bool {
    path == "externals.six" || path.starts_with("externals.six.")
}

fn check_from(checker: &mut Checker<'_>, import: &StmtImportFrom, module: &Identifier) {
    let names = &import.names;
    let has = |name: &str| names.iter().any(|a| a.name.as_str() == name);
    let range = import.range();
    let path = module.as_str();
    if path == "sklearn" {
        if let Some(alias) = names.iter().find(|a| selection(&a.name)) {
            let target = if alias.asname.is_some() {
                "model_selection".to_owned()
            } else {
                format!("model_selection as {}", alias.name)
            };
            checker.report_with_fix(
                &RULE,
                range,
                SELECTION,
                replace(alias.name.range(), &target, Applicability::Unsafe),
            );
        }
        return;
    }
    let Some(path) = path.strip_prefix("sklearn.") else {
        return;
    };
    match path {
        name if selection(name) => {
            let fix = replace(
                module.range(),
                "sklearn.model_selection",
                Applicability::Unsafe,
            );
            if names.iter().all(|a| exported("model_selection", &a.name)) {
                checker.report_with_fix(
                    &RULE,
                    module.range(),
                    format!(
                        "{module} was removed. Import these names from sklearn.model_selection."
                    ),
                    fix,
                );
            } else {
                checker.report_with_fix(&RULE, range, SELECTION, fix);
            }
        }
        "externals" => {
            if has("joblib") {
                let plain = matches!(&**names, [a] if a.asname.is_none())
                    && !checker
                        .tokens()
                        .in_range(range)
                        .iter()
                        .any(|t| t.kind() == TokenKind::Lpar);
                let fix = plain.then(|| replace(range, "import joblib", Applicability::Unsafe));
                checker.report_full(RULE.since("0.23"), RULE.severity, range, JOBLIB, fix);
            }
            if has("six") {
                checker.report(&RULE, range, SIX);
            }
        }
        "externals.joblib" => {
            let safety = if names
                .iter()
                .all(|a| JOBLIB_EXPORTS.binary_search(&a.name.as_str()).is_ok())
            {
                Applicability::Safe
            } else {
                Applicability::Unsafe
            };
            checker.report_with_fix(
                RULE.since("0.23"),
                module.range(),
                JOBLIB,
                replace(module.range(), "joblib", safety),
            );
        }
        name if is_six(name) => checker.report(&RULE, range, SIX),
        "datasets" if has("load_boston") => checker.report(RULE.since("1.0"), range, BOSTON),
        "preprocessing" if has("Imputer") => {
            let fix = imputer_import(checker, import);
            checker.report_full(&RULE, RULE.severity, range, IMPUTER, fix);
        }
        "feature_extraction.stop_words"
            if names
                .iter()
                .all(|a| a.name.as_str() == "ENGLISH_STOP_WORDS") =>
        {
            checker.report_with_fix(
                &RULE,
                module.range(),
                STOP_WORDS,
                replace(
                    module.range(),
                    "sklearn.feature_extraction.text",
                    Applicability::Safe,
                ),
            );
        }
        _ => private_module(checker, module, names),
    }
}

fn imputer_import(checker: &Checker<'_>, import: &StmtImportFrom) -> Option<Fix> {
    if checker
        .indexer()
        .comment_ranges()
        .intersects(import.range())
    {
        return None;
    }
    let mut imputers = import.names.iter().filter(|a| a.name.as_str() == "Imputer");
    let alias = imputers.next()?;
    if imputers.next().is_some() {
        return None;
    }
    let bound = alias.asname.as_ref().unwrap_or(&alias.name);
    let mut replacement = format!("from sklearn.impute import SimpleImputer as {bound}");
    let kept: Vec<_> = import
        .names
        .iter()
        .filter(|a| a.name.as_str() != "Imputer")
        .map(|a| match &a.asname {
            Some(asname) => format!("{} as {asname}", a.name),
            None => a.name.to_string(),
        })
        .collect();
    if !kept.is_empty() {
        let indent = crate::rules::arch::own_line_indentation(
            checker,
            checker.semantic().current_statement(),
        )?;
        replacement.push_str(checker.stylist().line_ending().as_str());
        replacement.push_str(indent);
        replacement.push_str("from sklearn.preprocessing import ");
        replacement.push_str(&kept.join(", "));
    }
    Some(Fix::unsafe_edit(Edit::range_replacement(
        replacement,
        import.range(),
    )))
}

fn private_module(checker: &mut Checker<'_>, module: &Identifier, names: &[Alias]) {
    let Some((parent, leaf)) = module.rsplit_once('.') else {
        return;
    };
    let Some(package) = parent.strip_prefix("sklearn.") else {
        return;
    };
    if package.contains('.')
        || package == "externals"
        || !leaf.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        || CURRENT_MODULES.binary_search(&module.as_str()).is_ok()
    {
        return;
    }
    if !names.is_empty() && names.iter().all(|a| exported(package, &a.name)) {
        let safe = HISTORICAL_MODULES.binary_search(&module.as_str()).is_ok()
            && !names.iter().any(|a| {
                matches!(
                    (package, a.name.as_str()),
                    ("neighbors", "VALID_METRICS") | ("utils", "all_estimators")
                )
            });
        let safety = if safe {
            Applicability::Safe
        } else {
            Applicability::Unsafe
        };
        checker.report_with_fix(
            &RULE,
            module.range(),
            format!(
                "{module} is unavailable in scikit-learn 1.9.1. Import these names from {parent}."
            ),
            replace(module.range(), parent, safety),
        );
        return;
    }
    let private = names.iter().any(|alias| {
        let name = alias.name.as_str();
        name.starts_with('_') && name.len() > 1
            || name
                .strip_prefix("Base")
                .is_some_and(|s| s.as_bytes().first().is_some_and(u8::is_ascii_uppercase))
    });
    let hint = if private {
        "The imported names are private and have no public replacement."
    } else if module == "sklearn.feature_extraction.stop_words"
        || names.iter().any(|a| a.name.as_str() == "SCORERS")
    {
        return;
    } else {
        "Import each name from its public module."
    };
    checker.report(
        &RULE,
        module.range(),
        format!("{module} is unavailable in scikit-learn 1.9.1. {hint}"),
    );
}

fn exported(package: &str, name: &str) -> bool {
    PUBLIC_NAMES
        .binary_search_by_key(&package, |(key, _)| *key)
        .is_ok_and(|index| PUBLIC_NAMES[index].1.binary_search(&name).is_ok())
}

pub fn check_grid(checker: &mut Checker<'_>, dict: &ExprDict) {
    for item in &dict.items {
        let Some(key) = item.key.as_ref().and_then(Expr::as_string_literal_expr) else {
            continue;
        };
        let key = key.value.to_str();
        if key != "max_features"
            && !key.strip_suffix("__max_features").is_some_and(|s| {
                !s.is_empty() && s.chars().all(|c| c == '_' || c.is_alphanumeric())
            })
        {
            continue;
        }
        let Expr::List(values) = &item.value else {
            continue;
        };
        for value in &values.elts {
            if matches!(value, Expr::StringLiteral(s) if s.value.to_str() == "auto") {
                checker.report(
                    &RULE,
                    value.range(),
                    "For max_features, use \"sqrt\" for classifiers or 1.0 for regressors.",
                );
            }
        }
    }
}

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if let Expr::Attribute(attr) = &*call.func
        && attr.attr.as_str() == "get_feature_names"
    {
        if !guarded(checker)
            && !checker.semantic().bindings.iter().any(|binding| {
                matches!(binding.kind, BindingKind::FunctionDefinition(_))
                    && binding.name(checker.source()) == "get_feature_names"
            })
        {
            checker.report_with_fix(
                RULE.since("1.0"),
                call.range(),
                "Use get_feature_names_out(), which returns an array since 1.0.",
                replace(
                    attr.attr.range(),
                    "get_feature_names_out",
                    Applicability::Unsafe,
                ),
            );
        }
        return;
    }
    let Some(qualified) = checker.semantic().resolve_qualified_name(&call.func) else {
        return;
    };
    let ["sklearn", .., name] = qualified.segments() else {
        return;
    };
    if !checker.resolves_unambiguously_to_module(&call.func, "sklearn") || guarded(checker) {
        return;
    }
    if call.func.is_attribute_expr() {
        match qualified.segments() {
            ["sklearn", "datasets", "load_boston"] => {
                checker.report(RULE.since("1.0"), call.range(), BOSTON);
            }
            ["sklearn", "preprocessing", "Imputer"] => {
                let fix = import_member(checker, "sklearn.impute", "SimpleImputer", call.start())
                    .map(|imports| {
                        Fix::unsafe_edits(
                            Edit::range_replacement("SimpleImputer".into(), call.func.range()),
                            imports,
                        )
                    });
                checker.report_full(&RULE, RULE.severity, call.range(), IMPUTER, fix);
            }
            _ => {}
        }
    }
    check_positional(checker, call, name);
    for kw in &call.arguments.keywords {
        if let Some(key) = kw.arg.as_ref() {
            check_keyword(checker, call, name, key, kw);
        }
    }
}

fn data_keyword(call: &ExprCall) -> bool {
    ["n", "y", "labels"]
        .iter()
        .any(|k| call.arguments.find_keyword(k).is_some())
}

fn check_positional(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let args = &call.arguments;
    if matches!(
        name,
        "KFold"
            | "StratifiedKFold"
            | "ShuffleSplit"
            | "StratifiedShuffleSplit"
            | "LeaveOneOut"
            | "LeavePOut"
    ) {
        if data_keyword(call)
            || (args.find_positional(0).is_some()
                && (name == "LeaveOneOut"
                    || args.find_positional(1).is_some()
                    || ["n_folds", "n_iter", "indices"]
                        .iter()
                        .any(|k| args.find_keyword(k).is_some())))
        {
            checker.report(
                &RULE,
                call.range(),
                format!(
                    "{name} takes settings such as n_splits. Pass the data to split(X, y) instead."
                ),
            );
        }
        return;
    }
    if args.args.is_empty() || args.args.iter().any(Expr::is_starred_expr) {
        return;
    }
    for (limit, symbols) in POSITIONAL_LIMITS.iter().enumerate().take(args.args.len()) {
        if symbols.binary_search(&name).is_ok() {
            let count = match limit {
                0 => "no positional arguments",
                1 => "at most 1 positional argument",
                2 => "at most 2 positional arguments",
                _ => "at most 3 positional arguments",
            };
            checker.report(
                &RULE,
                call.range(),
                format!("{name} takes {count}. Pass the rest by keyword."),
            );
            return;
        }
    }
}

fn check_renamed_keyword(
    checker: &mut Checker<'_>,
    call: &ExprCall,
    name: &str,
    key: &Identifier,
    kw: &Keyword,
    info: &RenamedKeyword,
) {
    let args = &call.arguments;
    if info.new == "alphas"
        && let Some(alphas) = args.find_keyword("alphas")
    {
        paired_alphas(checker, call, kw, alphas, key);
    } else if args.find_keyword(info.new).is_none()
        && (info.new != "n_splits" || (args.args.is_empty() && !data_keyword(call)))
    {
        // The renamed keywords require newer sklearn versions. The old splitters also took data.
        let positional_collision = info.max_positional.is_some_and(|max| {
            args.args.len() > max || args.args.iter().any(Expr::is_starred_expr)
        });
        let safety = if info.variant.is_some() && !has_unpacking(call) && !positional_collision {
            Applicability::Safe
        } else {
            Applicability::Unsafe
        };
        checker.report_with_fix(
            info.variant.unwrap_or_else(|| (&RULE).into()),
            key.range(),
            format!("{name} no longer takes {key}=. Write {}=.", info.new),
            replace(key.range(), info.new, safety),
        );
    }
}

fn check_keyword(
    checker: &mut Checker<'_>,
    call: &ExprCall,
    name: &str,
    key: &Identifier,
    kw: &Keyword,
) {
    let args = &call.arguments;
    if let Some(info) = renamed(name, key) {
        check_renamed_keyword(checker, call, name, key, kw, &info);
        return;
    }
    let value = string(kw);
    if let Some(old) = value
        && let Some((new, variant)) = replacement(name, key, old)
    {
        let fix = (checker.can_insert_quoted_string()
            && !checker
                .indexer()
                .comment_ranges()
                .intersects(kw.value.range()))
        .then(|| replace(kw.value.range(), new, Applicability::Safe));
        checker.report_full(
            variant,
            RULE.severity,
            kw.range(),
            format!("{name} no longer accepts {key}=\"{old}\". Write {key}={new}."),
            fix,
        );
        return;
    }
    match (name, key.as_str()) {
        ("LogisticRegression" | "LogisticRegressionCV", "multi_class") => {
            multi_class(checker, call, kw);
        }
        ("LogisticRegression", "penalty") if value == Some("none") => {
            let fix = if has_unpacking(call)
                || args.find_keyword("C").is_some()
                || args.find_keyword("l1_ratio").is_some()
                || checker.indexer().comment_ranges().intersects(kw.range())
            {
                None
            } else {
                no_penalty(checker, kw)
            };
            checker.report_full(
                RULE.since("1.2").replacement(&[1, 8]),
                RULE.severity,
                kw.range(),
                "Replace penalty=\"none\" with C=np.inf for no penalty.",
                fix,
            );
        }
        ("CalibratedClassifierCV", "cv") if value == Some("prefit") => prefit(checker, call, kw),
        (
            "SGDClassifier"
            | "SGDRegressor"
            | "Perceptron"
            | "PassiveAggressiveClassifier"
            | "PassiveAggressiveRegressor",
            "n_iter",
        ) => {
            iterations(checker, call, kw, key);
        }
        (_, "min_samples_split") if tree(name) && checker.slice(&kw.value) == "1" => {
            checker.report_with_fix(
                &RULE,
                kw.range(),
                "min_samples_split=1 is invalid. A node needs at least 2 samples to split.",
                replace(kw.value.range(), "2", Applicability::Safe),
            );
        }
        (_, "min_impurity_split") if tree(name) && !kw.value.is_none_literal_expr() => {
            let fix = args
                .find_keyword("min_impurity_decrease")
                .is_none()
                .then(|| replace(key.range(), "min_impurity_decrease", Applicability::Unsafe));
            checker.report_full(
                &RULE,
                RULE.severity,
                kw.range(),
                "Replace min_impurity_split with min_impurity_decrease.",
                fix,
            );
        }
        (
            "DecisionTreeClassifier"
            | "DecisionTreeRegressor"
            | "GradientBoostingClassifier"
            | "GradientBoostingRegressor",
            "max_features",
        ) if value == Some("auto") => {
            checker.report(
                RULE.since("1.1"),
                kw.range(),
                "Use \"sqrt\", \"log2\", a count, a fraction or None for max_features.",
            );
        }
        _ => dropped(checker, call, name, key, kw),
    }
}

fn dropped(checker: &mut Checker<'_>, call: &ExprCall, name: &str, key: &str, kw: &Keyword) {
    let is_false = matches!(&kw.value, Expr::BooleanLiteral(b) if !b.value);
    let mut range = call.range();
    let mut variant = Variant::from(&RULE);
    let (safe, hint) = match (name, key) {
        ("KMeans" | "MiniBatchKMeans", "n_jobs") => (
            name == "KMeans"
                && !contains_effect(&kw.value, |s| checker.semantic().has_builtin_binding(s)),
            "Drop it.",
        ),
        ("IsolationForest", "behaviour") => {
            (matches!(string(kw), Some("new" | "deprecated")), "Drop it.")
        }
        ("AdaBoostClassifier", "algorithm") => {
            variant = RULE.since("1.6").replacement(&[1, 6]);
            (
                // Before scikit-learn 1.6 the default was "SAMME.R", so dropping `algorithm="SAMME"`
                // changes behavior on older releases.
                string(kw) == Some("SAMME") && !has_unpacking(call),
                "Drop it. Only discrete SAMME is supported.",
            )
        }
        ("GridSearchCV" | "RandomizedSearchCV", "iid") => (is_false, "Drop it."),
        (_, "min_impurity_split") if tree(name) => {
            (true, "Drop min_impurity_split=None, the old default.")
        }
        (_, "normalize") => {
            variant = RULE.since("1.0");
            let Some(safety) = normalization(name) else {
                return;
            };
            if is_false {
                (
                    safety == Applicability::Safe,
                    "Drop normalize=False, the old default.",
                )
            } else {
                range = kw.range();
                (
                    false,
                    "Scale the features before fitting the model instead.",
                )
            }
        }
        _ => return,
    };
    let fix = remove(checker, call, kw).map(|edit| {
        if safe {
            Fix::safe_edit(edit)
        } else {
            Fix::unsafe_edit(edit)
        }
    });
    checker.report_full(
        variant,
        RULE.severity,
        range,
        format!("{name} no longer takes {key}=. {hint}"),
        fix,
    );
}

fn first_line(checker: &Checker<'_>, call: &ExprCall, kw: &Keyword) -> bool {
    checker.locator().line_index(call.start()) == checker.locator().line_index(kw.start())
}

fn iterations(checker: &mut Checker<'_>, call: &ExprCall, kw: &Keyword, key: &Identifier) {
    let rename = Edit::range_replacement("max_iter".into(), key.range());
    let fix = if call.arguments.find_keyword("max_iter").is_some() {
        None
    } else if has_unpacking(call) || call.arguments.find_keyword("tol").is_some() {
        Some(Fix::unsafe_edit(rename))
    } else {
        Some(Fix::safe_edits(
            rename,
            [Edit::insertion(", tol=None".into(), kw.end())],
        ))
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        kw.range(),
        "Replace n_iter with max_iter. Set tol=None to run every pass over the data.",
        fix,
    );
}

fn paired_alphas(
    checker: &mut Checker<'_>,
    call: &ExprCall,
    count: &Keyword,
    alphas: &Keyword,
    key: &Identifier,
) {
    let (range, fix) = if alphas.value.is_none_literal_expr()
        && !has_unpacking(call)
        && first_line(checker, call, count)
    {
        // Passing a count as alphas requires sklearn 1.7, just like the unpaired rename.
        let fix = remove(checker, call, alphas).map(|drop| {
            Fix::safe_edits(
                Edit::range_replacement("alphas".into(), key.range()),
                [drop],
            )
        });
        (call.range(), fix)
    } else {
        (
            count.range(),
            remove(checker, call, count).map(Fix::unsafe_edit),
        )
    };
    checker.report_full(
        RULE.since("1.7").replacement(&[1, 7]),
        RULE.severity,
        range,
        "n_alphas was removed. Pass the count or the sequence of values as alphas alone.",
        fix,
    );
}

fn multi_class(checker: &mut Checker<'_>, call: &ExprCall, kw: &Keyword) {
    let drop = remove(checker, call, kw);
    let mut range = call.range();
    let mut hint = "Drop multi_class. Multiclass fits use the multinomial loss.";
    let fix = match string(kw) {
        Some("auto") => drop.map(Fix::safe_edit),
        Some("multinomial") => drop.map(Fix::unsafe_edit),
        Some("ovr") if first_line(checker, call, kw) => {
            hint = "Use OneVsRestClassifier to fit one model per class.";
            drop.and_then(|edit| {
                wrap(
                    checker,
                    call.range(),
                    edit,
                    "sklearn.multiclass",
                    "OneVsRestClassifier",
                )
            })
        }
        _ => {
            range = kw.range();
            hint = "Use multinomial loss or wrap the model in OneVsRestClassifier.";
            drop.map(Fix::unsafe_edit)
        }
    };
    checker.report_full(
        RULE.since("1.5"),
        RULE.severity,
        range,
        format!("Logistic regression no longer takes multi_class=. {hint}"),
        fix,
    );
}

fn prefit(checker: &mut Checker<'_>, call: &ExprCall, kw: &Keyword) {
    let args = &call.arguments;
    let (range, fix) = if let Some(model) = args.find_argument_value("estimator", 0)
        && first_line(checker, call, kw)
        && !has_unpacking(call)
        && !args.args.iter().any(Expr::is_starred_expr)
    {
        let fix = remove(checker, call, kw).and_then(|edit| {
            wrap(
                checker,
                model.range(),
                edit,
                "sklearn.frozen",
                "FrozenEstimator",
            )
        });
        (call.range(), fix)
    } else {
        (kw.range(), None)
    };
    checker.report_full(
        RULE.since("1.6"),
        RULE.severity,
        range,
        "Replace cv=\"prefit\" by wrapping the fitted model in sklearn.frozen.FrozenEstimator.",
        fix,
    );
}

fn wrap(
    checker: &Checker<'_>,
    range: TextRange,
    drop: Edit,
    module: &str,
    wrapper: &str,
) -> Option<Fix> {
    let imports = import_member(checker, module, wrapper, range.start())?;
    Some(Fix::unsafe_edits(
        drop,
        imports.chain([
            Edit::insertion(format!("{wrapper}("), range.start()),
            Edit::insertion(")".into(), range.end()),
        ]),
    ))
}

struct RenamedKeyword {
    new: &'static str,
    variant: Option<Variant>,
    max_positional: Option<usize>,
}

fn renamed(name: &str, key: &str) -> Option<RenamedKeyword> {
    let (new, variant, max_positional) = match (name, key) {
        ("OneHotEncoder", "sparse") => (
            "sparse_output",
            Some(RULE.since("1.2").replacement(&[1, 2])),
            None,
        ),
        (
            "BaggingClassifier"
            | "BaggingRegressor"
            | "AdaBoostClassifier"
            | "AdaBoostRegressor"
            | "CalibratedClassifierCV",
            "base_estimator",
        ) => (
            "estimator",
            Some(RULE.since("1.2").replacement(&[1, 2])),
            Some(0),
        ),
        ("TSNE", "n_iter") => (
            "max_iter",
            Some(RULE.since("1.5").replacement(&[1, 5])),
            None,
        ),
        ("RidgeCV" | "RidgeClassifierCV", "store_cv_values") => (
            "store_cv_results",
            Some(RULE.since("1.5").replacement(&[1, 5])),
            None,
        ),
        ("check_array" | "check_X_y", "force_all_finite") => (
            "ensure_all_finite",
            Some(RULE.since("1.6").replacement(&[1, 6])),
            None,
        ),
        ("AgglomerativeClustering" | "FeatureAgglomeration", "affinity") => {
            ("metric", Some(RULE.since("1.2").replacement(&[1, 2])), None)
        }
        ("LassoCV" | "ElasticNetCV" | "MultiTaskLassoCV" | "MultiTaskElasticNetCV", "n_alphas") => {
            ("alphas", Some(RULE.since("1.7").replacement(&[1, 7])), None)
        }
        ("KFold" | "StratifiedKFold" | "GroupKFold", "n_folds") => ("n_splits", None, None),
        ("ShuffleSplit" | "StratifiedShuffleSplit" | "GroupShuffleSplit", "n_iter") => {
            ("n_splits", None, None)
        }
        _ => return None,
    };
    Some(RenamedKeyword {
        new,
        variant,
        max_positional,
    })
}

fn replacement(name: &str, key: &str, value: &str) -> Option<(&'static str, Variant)> {
    match (name, key, value) {
        (
            "RandomForestClassifier" | "ExtraTreesClassifier" | "ExtraTreeClassifier",
            "max_features",
            "auto",
        ) => Some(("\"sqrt\"", RULE.since("1.1"))),
        (
            "RandomForestRegressor" | "ExtraTreesRegressor" | "ExtraTreeRegressor",
            "max_features",
            "auto",
        ) => Some(("1.0", RULE.since("1.1"))),
        // `loss="log_loss"` was added in scikit-learn 1.1.
        ("SGDClassifier", "loss", "log") => {
            Some(("\"log_loss\"", RULE.since("1.1").replacement(&[1, 1])))
        }
        // `"squared_error"` and `"absolute_error"` were added in scikit-learn 1.0.
        (
            "DecisionTreeRegressor"
            | "ExtraTreeRegressor"
            | "RandomForestRegressor"
            | "ExtraTreesRegressor",
            "criterion",
            "mse",
        ) => Some(("\"squared_error\"", RULE.since("1.0").replacement(&[1, 0]))),
        (
            "DecisionTreeRegressor"
            | "ExtraTreeRegressor"
            | "RandomForestRegressor"
            | "ExtraTreesRegressor",
            "criterion",
            "mae",
        ) => Some(("\"absolute_error\"", RULE.since("1.0").replacement(&[1, 0]))),
        ("GradientBoostingRegressor", "loss", "ls") => {
            Some(("\"squared_error\"", RULE.since("1.0").replacement(&[1, 0])))
        }
        ("GradientBoostingClassifier", "loss", "deviance") => {
            Some(("\"log_loss\"", RULE.since("1.1").replacement(&[1, 1])))
        }
        _ => None,
    }
}

fn tree(name: &str) -> bool {
    matches!(
        name,
        "DecisionTreeClassifier"
            | "DecisionTreeRegressor"
            | "ExtraTreeClassifier"
            | "ExtraTreeRegressor"
            | "RandomForestClassifier"
            | "RandomForestRegressor"
            | "ExtraTreesClassifier"
            | "ExtraTreesRegressor"
            | "GradientBoostingClassifier"
            | "GradientBoostingRegressor"
    )
}

fn normalization(name: &str) -> Option<Applicability> {
    match name {
        "LinearRegression"
        | "Ridge"
        | "RidgeCV"
        | "RidgeClassifier"
        | "RidgeClassifierCV"
        | "Lasso"
        | "LassoCV"
        | "ElasticNet"
        | "ElasticNetCV"
        | "BayesianRidge"
        | "ARDRegression"
        | "MultiTaskLasso"
        | "MultiTaskElasticNet"
        | "MultiTaskLassoCV"
        | "MultiTaskElasticNetCV" => Some(Applicability::Safe),
        "Lars"
        | "LarsCV"
        | "LassoLars"
        | "LassoLarsCV"
        | "LassoLarsIC"
        | "OrthogonalMatchingPursuit"
        | "OrthogonalMatchingPursuitCV" => Some(Applicability::Unsafe),
        _ => None,
    }
}

// Sorted tables extracted from removed-in-sklearn.json. The index is the maximum
// positional argument count for every symbol in that group (variants 61–64).
static POSITIONAL_LIMITS: [&[&str]; 4] = [
    &[
        "ARDRegression",
        "AdditiveChi2Sampler",
        "AffinityPropagation",
        "BayesianGaussianMixture",
        "BayesianRidge",
        "BernoulliNB",
        "Binarizer",
        "Birch",
        "CategoricalNB",
        "ComplementNB",
        "DecisionBoundaryDisplay",
        "DecisionTreeClassifier",
        "DecisionTreeRegressor",
        "DetCurveDisplay",
        "DictVectorizer",
        "DummyClassifier",
        "DummyRegressor",
        "ElasticNetCV",
        "EllipticEnvelope",
        "EmpiricalCovariance",
        "EstimatorCheckFailedWarning",
        "ExtraTreeClassifier",
        "ExtraTreeRegressor",
        "GammaRegressor",
        "GaussianNB",
        "GradientBoostingClassifier",
        "GradientBoostingRegressor",
        "GraphicalLassoCV",
        "HuberRegressor",
        "InconsistentVersionWarning",
        "IsolationForest",
        "Isomap",
        "IsotonicRegression",
        "KNNImputer",
        "KNeighborsTransformer",
        "KernelDensity",
        "LabelBinarizer",
        "Lars",
        "LarsCV",
        "LassoCV",
        "LassoLarsCV",
        "LearningCurveDisplay",
        "LedoitWolf",
        "LinearRegression",
        "LinearSVR",
        "LocallyLinearEmbedding",
        "LogisticRegressionCV",
        "MaxAbsScaler",
        "MeanShift",
        "MinCovDet",
        "MissingIndicator",
        "MultiLabelBinarizer",
        "MultiTaskElasticNetCV",
        "MultiTaskLassoCV",
        "MultinomialNB",
        "NearestNeighbors",
        "NuSVC",
        "NuSVR",
        "OAS",
        "OPTICS",
        "OneClassSVM",
        "OneHotEncoder",
        "OrdinalEncoder",
        "OrthogonalMatchingPursuit",
        "OrthogonalMatchingPursuitCV",
        "ParamsDict",
        "PassiveAggressiveClassifier",
        "PassiveAggressiveRegressor",
        "Perceptron",
        "PoissonRegressor",
        "PolynomialCountSketch",
        "PredictionErrorDisplay",
        "QuadraticDiscriminantAnalysis",
        "QuantileRegressor",
        "QuantileTransformer",
        "RBFSampler",
        "RadiusNeighborsTransformer",
        "RobustScaler",
        "RocCurveDisplay",
        "SVC",
        "SVR",
        "ScoringMonitor",
        "ShrunkCovariance",
        "SimpleImputer",
        "SkewedChi2Sampler",
        "StandardScaler",
        "TheilSenRegressor",
        "TweedieRegressor",
        "UnsetMetadataPassedError",
        "ValidationCurveDisplay",
        "cluster_optics_dbscan",
        "cluster_optics_xi",
        "fetch_20newsgroups",
        "fetch_20newsgroups_vectorized",
        "fetch_california_housing",
        "fetch_covtype",
        "fetch_kddcup99",
        "fetch_lfw_pairs",
        "fetch_lfw_people",
        "fetch_olivetti_faces",
        "fetch_rcv1",
        "fetch_species_distributions",
        "load_breast_cancer",
        "load_diabetes",
        "load_digits",
        "load_iris",
        "load_linnerud",
        "load_wine",
        "make_gaussian_quantiles",
    ],
    &[
        "AdaBoostClassifier",
        "AdaBoostRegressor",
        "AgglomerativeClustering",
        "BernoulliRBM",
        "BisectingKMeans",
        "CCA",
        "CalibratedClassifierCV",
        "ClassicalMDS",
        "ClassifierChain",
        "ColumnTransformer",
        "ConfusionMatrixDisplay",
        "DBSCAN",
        "DictionaryLearning",
        "ElasticNet",
        "ExtraTreesClassifier",
        "ExtraTreesRegressor",
        "FactorAnalysis",
        "FastICA",
        "FeatureAgglomeration",
        "FeatureHasher",
        "FeatureUnion",
        "FixedThresholdClassifier",
        "GaussianMixture",
        "GaussianProcessClassifier",
        "GaussianProcessRegressor",
        "GaussianRandomProjection",
        "GenericUnivariateSelect",
        "GraphicalLasso",
        "HistGradientBoostingClassifier",
        "HistGradientBoostingRegressor",
        "IncrementalPCA",
        "IterativeImputer",
        "KBinsDiscretizer",
        "KMeans",
        "KNeighborsClassifier",
        "KNeighborsRegressor",
        "KernelPCA",
        "KernelRidge",
        "LabelPropagation",
        "LabelSpreading",
        "Lasso",
        "LassoLars",
        "LassoLarsIC",
        "LatentDirichletAllocation",
        "LocalOutlierFactor",
        "LogisticRegression",
        "MDS",
        "MinMaxScaler",
        "MiniBatchDictionaryLearning",
        "MiniBatchKMeans",
        "MiniBatchNMF",
        "MiniBatchSparsePCA",
        "MultiOutputClassifier",
        "MultiOutputRegressor",
        "MultiTaskElasticNet",
        "MultiTaskLasso",
        "NMF",
        "NearestCentroid",
        "NeighborhoodComponentsAnalysis",
        "Normalizer",
        "Nystroem",
        "OneVsOneClassifier",
        "OneVsRestClassifier",
        "OutputCodeClassifier",
        "PCA",
        "PLSCanonical",
        "PLSRegression",
        "PLSSVD",
        "PartialDependenceDisplay",
        "Pipeline",
        "PolynomialFeatures",
        "PowerTransformer",
        "RANSACRegressor",
        "RFE",
        "RFECV",
        "RadiusNeighborsClassifier",
        "RadiusNeighborsRegressor",
        "RandomForestClassifier",
        "RandomForestRegressor",
        "RandomTreesEmbedding",
        "RegressorChain",
        "Ridge",
        "RidgeCV",
        "RidgeClassifier",
        "RidgeClassifierCV",
        "SGDClassifier",
        "SGDRegressor",
        "SelectFdr",
        "SelectFpr",
        "SelectFromModel",
        "SelectFwe",
        "SelectKBest",
        "SelectPercentile",
        "SequentialFeatureSelector",
        "SparseCoder",
        "SparsePCA",
        "SparseRandomProjection",
        "SpectralBiclustering",
        "SpectralClustering",
        "SpectralCoclustering",
        "SpectralEmbedding",
        "StrOptions",
        "TSNE",
        "TimeSeriesSplit",
        "TransformedTargetRegressor",
        "TruncatedSVD",
        "TunedThresholdClassifierCV",
        "VotingClassifier",
        "VotingRegressor",
        "affinity_propagation",
        "binarize",
        "compute_class_weight",
        "compute_optics_graph",
        "empirical_covariance",
        "estimate_bandwidth",
        "export_text",
        "fetch_openml",
        "img_to_graph",
        "isotonic_regression",
        "johnson_lindenstrauss_min_dim",
        "label_binarize",
        "ledoit_wolf",
        "load_files",
        "load_svmlight_file",
        "load_svmlight_files",
        "locally_linear_embedding",
        "make_circles",
        "make_column_selector",
        "make_friedman2",
        "make_friedman3",
        "make_hastie_10_2",
        "make_moons",
        "make_s_curve",
        "make_scorer",
        "make_sparse_coded_signal",
        "make_sparse_spd_matrix",
        "make_spd_matrix",
        "make_swiss_roll",
        "maxabs_scale",
        "mean_shift",
        "plot_tree",
        "quantile_transform",
        "robust_scale",
        "spectral_clustering",
        "spectral_embedding",
        "ward_tree",
    ],
    &[
        "BaggingClassifier",
        "BaggingRegressor",
        "FunctionTransformer",
        "GridSearchCV",
        "HalvingGridSearchCV",
        "HalvingRandomSearchCV",
        "LinearSVC",
        "MLPClassifier",
        "ParameterSampler",
        "PrecisionRecallDisplay",
        "RandomizedSearchCV",
        "SplineTransformer",
        "StackingClassifier",
        "StackingRegressor",
        "accuracy_score",
        "adjusted_mutual_info_score",
        "average_precision_score",
        "balanced_accuracy_score",
        "brier_score_loss",
        "calibration_curve",
        "check_array",
        "check_cv",
        "check_is_fitted",
        "check_scoring",
        "class_likelihood_ratios",
        "classification_report",
        "cohen_kappa_score",
        "compute_sample_weight",
        "confusion_matrix",
        "confusion_matrix_at_thresholds",
        "consensus_score",
        "coverage_error",
        "d2_absolute_error_score",
        "d2_brier_score",
        "d2_log_loss_score",
        "d2_pinball_score",
        "d2_tweedie_score",
        "dbscan",
        "dcg_score",
        "dict_learning",
        "dict_learning_online",
        "enet_path",
        "euclidean_distances",
        "explained_variance_score",
        "export_graphviz",
        "f1_score",
        "f_regression",
        "fastica",
        "fbeta_score",
        "gen_batches",
        "gen_even_slices",
        "graphical_lasso",
        "hamming_loss",
        "hinge_loss",
        "homogeneity_completeness_v_measure",
        "jaccard_score",
        "k_means",
        "kmeans_plusplus",
        "kneighbors_graph",
        "l1_min_c",
        "label_ranking_average_precision_score",
        "label_ranking_loss",
        "lars_path_gram",
        "lasso_path",
        "log_loss",
        "make_biclusters",
        "make_blobs",
        "make_checkerboard",
        "make_classification",
        "make_friedman1",
        "make_low_rank_matrix",
        "make_multilabel_classification",
        "make_regression",
        "make_sparse_uncorrelated",
        "matthews_corrcoef",
        "mean_absolute_error",
        "mean_absolute_percentage_error",
        "mean_gamma_deviance",
        "mean_pinball_loss",
        "mean_poisson_deviance",
        "mean_squared_error",
        "mean_squared_log_error",
        "mean_tweedie_deviance",
        "median_absolute_error",
        "minmax_scale",
        "multilabel_confusion_matrix",
        "mutual_info_classif",
        "mutual_info_regression",
        "mutual_info_score",
        "nan_euclidean_distances",
        "ndcg_score",
        "normalized_mutual_info_score",
        "orthogonal_mp",
        "orthogonal_mp_gram",
        "pairwise_distances_argmin",
        "pairwise_distances_argmin_min",
        "pairwise_distances_chunked",
        "power_transform",
        "precision_recall_curve",
        "precision_recall_fscore_support",
        "precision_score",
        "r2_score",
        "r_regression",
        "radius_neighbors_graph",
        "randomized_svd",
        "recall_score",
        "roc_auc_score",
        "roc_curve",
        "root_mean_squared_error",
        "root_mean_squared_log_error",
        "safe_sparse_dot",
        "silhouette_samples",
        "silhouette_score",
        "sparse_encode",
        "top_k_accuracy_score",
        "trustworthiness",
        "v_measure_score",
        "zero_one_loss",
    ],
    &[
        "CalibrationDisplay",
        "MLPRegressor",
        "check_X_y",
        "cross_val_predict",
        "cross_val_score",
        "cross_validate",
        "dump_svmlight_file",
        "grid_to_graph",
        "lars_path",
        "learning_curve",
        "metric_at_thresholds",
        "pairwise_distances",
        "pairwise_kernels",
        "partial_dependence",
        "permutation_importance",
        "permutation_test_score",
        "ridge_regression",
        "validation_curve",
    ],
];

static JOBLIB_EXPORTS: &[&str] = &[
    "Logger",
    "MemorizedResult",
    "Memory",
    "Parallel",
    "PrintTime",
    "cpu_count",
    "delayed",
    "dump",
    "effective_n_jobs",
    "hash",
    "load",
    "parallel_backend",
    "register_compressor",
    "register_parallel_backend",
    "register_store_backend",
    "wrap_non_picklable_objects",
];

// Only paths with two segments below sklearn can match variants 9–12.
static CURRENT_MODULES: &[&str] = &[
    "sklearn.datasets.data",
    "sklearn.datasets.descr",
    "sklearn.datasets.images",
    "sklearn.experimental.enable_halving_search_cv",
    "sklearn.experimental.enable_hist_gradient_boosting",
    "sklearn.experimental.enable_iterative_imputer",
    "sklearn.externals.array_api_compat",
    "sklearn.externals.array_api_extra",
    "sklearn.externals.conftest",
    "sklearn.feature_extraction.image",
    "sklearn.feature_extraction.text",
    "sklearn.gaussian_process.kernels",
    "sklearn.metrics.cluster",
    "sklearn.metrics.pairwise",
    "sklearn.tests.metadata_routing_common",
    "sklearn.tests.test_base",
    "sklearn.tests.test_build",
    "sklearn.tests.test_calibration",
    "sklearn.tests.test_check_build",
    "sklearn.tests.test_common",
    "sklearn.tests.test_config",
    "sklearn.tests.test_discriminant_analysis",
    "sklearn.tests.test_docstring_parameters",
    "sklearn.tests.test_docstring_parameters_consistency",
    "sklearn.tests.test_docstrings",
    "sklearn.tests.test_dummy",
    "sklearn.tests.test_init",
    "sklearn.tests.test_isotonic",
    "sklearn.tests.test_kernel_approximation",
    "sklearn.tests.test_kernel_ridge",
    "sklearn.tests.test_metadata_routing",
    "sklearn.tests.test_metaestimators",
    "sklearn.tests.test_metaestimators_metadata_routing",
    "sklearn.tests.test_min_dependencies_consistency",
    "sklearn.tests.test_multiclass",
    "sklearn.tests.test_multioutput",
    "sklearn.tests.test_naive_bayes",
    "sklearn.tests.test_pipeline",
    "sklearn.tests.test_public_functions",
    "sklearn.tests.test_random_projection",
    "sklearn.utils.arrayfuncs",
    "sklearn.utils.class_weight",
    "sklearn.utils.deprecation",
    "sklearn.utils.discovery",
    "sklearn.utils.estimator_checks",
    "sklearn.utils.extmath",
    "sklearn.utils.fixes",
    "sklearn.utils.graph",
    "sklearn.utils.metadata_routing",
    "sklearn.utils.metaestimators",
    "sklearn.utils.multiclass",
    "sklearn.utils.murmurhash",
    "sklearn.utils.optimize",
    "sklearn.utils.parallel",
    "sklearn.utils.random",
    "sklearn.utils.sparsefuncs",
    "sklearn.utils.sparsefuncs_fast",
    "sklearn.utils.stats",
    "sklearn.utils.validation",
];

static HISTORICAL_MODULES: &[&str] = &[
    "sklearn.cluster.affinity_propagation_",
    "sklearn.cluster.bicluster",
    "sklearn.cluster.birch",
    "sklearn.cluster.dbscan_",
    "sklearn.cluster.hierarchical",
    "sklearn.cluster.k_means_",
    "sklearn.cluster.mean_shift_",
    "sklearn.cluster.optics_",
    "sklearn.cluster.spectral",
    "sklearn.covariance.elliptic_envelope",
    "sklearn.covariance.empirical_covariance_",
    "sklearn.covariance.graph_lasso_",
    "sklearn.covariance.outlier_detection",
    "sklearn.covariance.robust_covariance",
    "sklearn.covariance.shrunk_covariance_",
    "sklearn.cross_decomposition.cca_",
    "sklearn.cross_decomposition.pls_",
    "sklearn.datasets.base",
    "sklearn.datasets.california_housing",
    "sklearn.datasets.covtype",
    "sklearn.datasets.kddcup99",
    "sklearn.datasets.lfw",
    "sklearn.datasets.mlcomp",
    "sklearn.datasets.mldata",
    "sklearn.datasets.olivetti_faces",
    "sklearn.datasets.openml",
    "sklearn.datasets.rcv1",
    "sklearn.datasets.samples_generator",
    "sklearn.datasets.species_distributions",
    "sklearn.datasets.svmlight_format",
    "sklearn.datasets.twenty_newsgroups",
    "sklearn.decomposition.dict_learning",
    "sklearn.decomposition.factor_analysis",
    "sklearn.decomposition.fastica_",
    "sklearn.decomposition.incremental_pca",
    "sklearn.decomposition.kernel_pca",
    "sklearn.decomposition.nmf",
    "sklearn.decomposition.online_lda",
    "sklearn.decomposition.pca",
    "sklearn.decomposition.sparse_pca",
    "sklearn.decomposition.truncated_svd",
    "sklearn.ensemble.bagging",
    "sklearn.ensemble.base",
    "sklearn.ensemble.forest",
    "sklearn.ensemble.gradient_boosting",
    "sklearn.ensemble.iforest",
    "sklearn.ensemble.voting",
    "sklearn.ensemble.voting_classifier",
    "sklearn.ensemble.weight_boosting",
    "sklearn.feature_extraction.dict_vectorizer",
    "sklearn.feature_extraction.hashing",
    "sklearn.feature_selection.base",
    "sklearn.feature_selection.from_model",
    "sklearn.feature_selection.mutual_info",
    "sklearn.feature_selection.mutual_info_",
    "sklearn.feature_selection.rfe",
    "sklearn.feature_selection.univariate_selection",
    "sklearn.feature_selection.variance_threshold",
    "sklearn.gaussian_process.gpc",
    "sklearn.gaussian_process.gpr",
    "sklearn.inspection.partial_dependence",
    "sklearn.linear_model.base",
    "sklearn.linear_model.bayes",
    "sklearn.linear_model.coordinate_descent",
    "sklearn.linear_model.huber",
    "sklearn.linear_model.least_angle",
    "sklearn.linear_model.logistic",
    "sklearn.linear_model.omp",
    "sklearn.linear_model.passive_aggressive",
    "sklearn.linear_model.perceptron",
    "sklearn.linear_model.randomized_l1",
    "sklearn.linear_model.ransac",
    "sklearn.linear_model.ridge",
    "sklearn.linear_model.stochastic_gradient",
    "sklearn.linear_model.theil_sen",
    "sklearn.manifold.isomap",
    "sklearn.manifold.locally_linear",
    "sklearn.manifold.mds",
    "sklearn.manifold.spectral_embedding_",
    "sklearn.manifold.t_sne",
    "sklearn.metrics.classification",
    "sklearn.metrics.ranking",
    "sklearn.metrics.regression",
    "sklearn.metrics.scorer",
    "sklearn.mixture.bayesian_mixture",
    "sklearn.mixture.gaussian_mixture",
    "sklearn.neighbors.ball_tree",
    "sklearn.neighbors.base",
    "sklearn.neighbors.classification",
    "sklearn.neighbors.graph",
    "sklearn.neighbors.kd_tree",
    "sklearn.neighbors.kde",
    "sklearn.neighbors.lof",
    "sklearn.neighbors.nca",
    "sklearn.neighbors.nearest_centroid",
    "sklearn.neighbors.regression",
    "sklearn.neighbors.unsupervised",
    "sklearn.neural_network.multilayer_perceptron",
    "sklearn.neural_network.rbm",
    "sklearn.preprocessing.data",
    "sklearn.preprocessing.label",
    "sklearn.semi_supervised.label_propagation",
    "sklearn.svm.bounds",
    "sklearn.svm.classes",
    "sklearn.tree.export",
    "sklearn.tree.tree",
    "sklearn.utils.arpack",
    "sklearn.utils.mocking",
    "sklearn.utils.sparsetools",
    "sklearn.utils.testing",
];

static PUBLIC_NAMES: &[(&str, &[&str])] = &[
    (
        "base",
        &[
            "AttrsDict",
            "BaseEstimator",
            "BiclusterMixin",
            "ClassNamePrefixFeaturesOutMixin",
            "ClassifierMixin",
            "ClassifierTags",
            "ClusterMixin",
            "DensityMixin",
            "InconsistentVersionWarning",
            "MetaEstimatorMixin",
            "MultiOutputMixin",
            "OneToOneFeatureMixin",
            "OutlierMixin",
            "ParamsDict",
            "RegressorMixin",
            "RegressorTags",
            "ReprHTMLMixin",
            "Tags",
            "TargetTags",
            "TransformerMixin",
            "TransformerTags",
            "check_array",
            "check_is_fitted",
            "clone",
            "config_context",
            "copy",
            "defaultdict",
            "estimator_html_repr",
            "functools",
            "get_config",
            "get_tags",
            "inspect",
            "is_classifier",
            "is_clusterer",
            "is_outlier_detector",
            "is_pandas_na",
            "is_regressor",
            "is_scalar_nan",
            "np",
            "numbers",
            "platform",
            "re",
            "validate_parameter_constraints",
            "warnings",
        ],
    ),
    (
        "calibration",
        &[
            "BaseEstimator",
            "CalibratedClassifierCV",
            "CalibrationDisplay",
            "ClassifierMixin",
            "FrozenEstimator",
            "HalfBinomialLoss",
            "HalfMultinomialLoss",
            "HalfMultinomialLossArrayAPI",
            "HasMethods",
            "Integral",
            "Interval",
            "IsotonicRegression",
            "LabelEncoder",
            "LeaveOneOut",
            "LinearSVC",
            "MetaEstimatorMixin",
            "MetadataRouter",
            "MethodMapping",
            "Parallel",
            "Real",
            "RegressorMixin",
            "StrOptions",
            "calibration_curve",
            "check_array",
            "check_classification_targets",
            "check_consistent_length",
            "check_cv",
            "check_is_fitted",
            "clone",
            "column_or_1d",
            "cross_val_predict",
            "delayed",
            "expit",
            "get_namespace",
            "get_namespace_and_device",
            "get_tags",
            "indexable",
            "label_binarize",
            "log",
            "minimize",
            "minimize_scalar",
            "move_to",
            "np",
            "process_routing",
            "signature",
            "softmax",
            "validate_params",
            "warnings",
            "xpx",
        ],
    ),
    (
        "callback",
        &[
            "AutoPropagatedCallback",
            "CallbackContext",
            "CallbackSupportMixin",
            "FitCallback",
            "ProgressBar",
            "ScoringMonitor",
            "ScoringMonitorLog",
            "with_callbacks",
        ],
    ),
    (
        "cluster",
        &[
            "AffinityPropagation",
            "AgglomerativeClustering",
            "Birch",
            "BisectingKMeans",
            "DBSCAN",
            "FeatureAgglomeration",
            "HDBSCAN",
            "KMeans",
            "MeanShift",
            "MiniBatchKMeans",
            "OPTICS",
            "SpectralBiclustering",
            "SpectralClustering",
            "SpectralCoclustering",
            "affinity_propagation",
            "cluster_optics_dbscan",
            "cluster_optics_xi",
            "compute_optics_graph",
            "dbscan",
            "estimate_bandwidth",
            "get_bin_seeds",
            "k_means",
            "kmeans_plusplus",
            "linkage_tree",
            "mean_shift",
            "spectral_clustering",
            "ward_tree",
        ],
    ),
    (
        "compose",
        &[
            "ColumnTransformer",
            "TransformedTargetRegressor",
            "make_column_selector",
            "make_column_transformer",
        ],
    ),
    (
        "covariance",
        &[
            "EllipticEnvelope",
            "EmpiricalCovariance",
            "GraphicalLasso",
            "GraphicalLassoCV",
            "LedoitWolf",
            "MinCovDet",
            "OAS",
            "ShrunkCovariance",
            "empirical_covariance",
            "fast_mcd",
            "graphical_lasso",
            "ledoit_wolf",
            "ledoit_wolf_shrinkage",
            "log_likelihood",
            "oas",
            "shrunk_covariance",
        ],
    ),
    (
        "cross_decomposition",
        &["CCA", "PLSCanonical", "PLSRegression", "PLSSVD"],
    ),
    (
        "datasets",
        &[
            "clear_data_home",
            "dump_svmlight_file",
            "fetch_20newsgroups",
            "fetch_20newsgroups_vectorized",
            "fetch_california_housing",
            "fetch_covtype",
            "fetch_file",
            "fetch_kddcup99",
            "fetch_lfw_pairs",
            "fetch_lfw_people",
            "fetch_olivetti_faces",
            "fetch_openml",
            "fetch_rcv1",
            "fetch_species_distributions",
            "get_data_home",
            "load_breast_cancer",
            "load_diabetes",
            "load_digits",
            "load_files",
            "load_iris",
            "load_linnerud",
            "load_sample_image",
            "load_sample_images",
            "load_svmlight_file",
            "load_svmlight_files",
            "load_wine",
            "make_biclusters",
            "make_blobs",
            "make_checkerboard",
            "make_circles",
            "make_classification",
            "make_friedman1",
            "make_friedman2",
            "make_friedman3",
            "make_gaussian_quantiles",
            "make_hastie_10_2",
            "make_low_rank_matrix",
            "make_moons",
            "make_multilabel_classification",
            "make_regression",
            "make_s_curve",
            "make_sparse_coded_signal",
            "make_sparse_spd_matrix",
            "make_sparse_uncorrelated",
            "make_spd_matrix",
            "make_swiss_roll",
        ],
    ),
    (
        "decomposition",
        &[
            "DictionaryLearning",
            "FactorAnalysis",
            "FastICA",
            "IncrementalPCA",
            "KernelPCA",
            "LatentDirichletAllocation",
            "MiniBatchDictionaryLearning",
            "MiniBatchNMF",
            "MiniBatchSparsePCA",
            "NMF",
            "PCA",
            "SparseCoder",
            "SparsePCA",
            "TruncatedSVD",
            "dict_learning",
            "dict_learning_online",
            "fastica",
            "non_negative_factorization",
            "randomized_svd",
            "sparse_encode",
        ],
    ),
    (
        "discriminant_analysis",
        &[
            "LinearDiscriminantAnalysis",
            "QuadraticDiscriminantAnalysis",
        ],
    ),
    (
        "dummy",
        &[
            "BaseEstimator",
            "ClassifierMixin",
            "DummyClassifier",
            "DummyRegressor",
            "Integral",
            "Interval",
            "MultiOutputMixin",
            "Real",
            "RegressorMixin",
            "StrOptions",
            "check_array",
            "check_consistent_length",
            "check_is_fitted",
            "check_random_state",
            "class_distribution",
            "np",
            "sp",
            "validate_data",
            "warnings",
        ],
    ),
    (
        "ensemble",
        &[
            "AdaBoostClassifier",
            "AdaBoostRegressor",
            "BaggingClassifier",
            "BaggingRegressor",
            "BaseEnsemble",
            "ExtraTreesClassifier",
            "ExtraTreesRegressor",
            "GradientBoostingClassifier",
            "GradientBoostingRegressor",
            "HistGradientBoostingClassifier",
            "HistGradientBoostingRegressor",
            "IsolationForest",
            "RandomForestClassifier",
            "RandomForestRegressor",
            "RandomTreesEmbedding",
            "StackingClassifier",
            "StackingRegressor",
            "VotingClassifier",
            "VotingRegressor",
        ],
    ),
    (
        "exceptions",
        &[
            "ConvergenceWarning",
            "DataConversionWarning",
            "DataDimensionalityWarning",
            "EfficiencyWarning",
            "EstimatorCheckFailedWarning",
            "FitFailedWarning",
            "NotFittedError",
            "PositiveSpectrumWarning",
            "SkipTestWarning",
            "UndefinedMetricWarning",
            "UnsetMetadataPassedError",
        ],
    ),
    (
        "experimental",
        &["enable_halving_search_cv", "enable_iterative_imputer"],
    ),
    ("externals", &["array_api_compat", "array_api_extra"]),
    (
        "feature_extraction",
        &[
            "DictVectorizer",
            "FeatureHasher",
            "grid_to_graph",
            "image",
            "img_to_graph",
            "text",
        ],
    ),
    (
        "feature_selection",
        &[
            "GenericUnivariateSelect",
            "RFE",
            "RFECV",
            "SelectFdr",
            "SelectFpr",
            "SelectFromModel",
            "SelectFwe",
            "SelectKBest",
            "SelectPercentile",
            "SelectorMixin",
            "SequentialFeatureSelector",
            "VarianceThreshold",
            "chi2",
            "f_classif",
            "f_oneway",
            "f_regression",
            "mutual_info_classif",
            "mutual_info_regression",
            "r_regression",
        ],
    ),
    ("frozen", &["FrozenEstimator"]),
    (
        "gaussian_process",
        &[
            "GaussianProcessClassifier",
            "GaussianProcessRegressor",
            "kernels",
        ],
    ),
    (
        "impute",
        &[
            "IterativeImputer",
            "KNNImputer",
            "MissingIndicator",
            "SimpleImputer",
        ],
    ),
    (
        "inspection",
        &[
            "DecisionBoundaryDisplay",
            "PartialDependenceDisplay",
            "partial_dependence",
            "permutation_importance",
        ],
    ),
    (
        "isotonic",
        &[
            "IsotonicRegression",
            "check_increasing",
            "isotonic_regression",
        ],
    ),
    (
        "kernel_approximation",
        &[
            "AdditiveChi2Sampler",
            "BaseEstimator",
            "ClassNamePrefixFeaturesOutMixin",
            "Integral",
            "Interval",
            "KERNEL_PARAMS",
            "Nystroem",
            "PAIRWISE_KERNEL_FUNCTIONS",
            "PolynomialCountSketch",
            "RBFSampler",
            "Real",
            "SkewedChi2Sampler",
            "StrOptions",
            "TransformerMixin",
            "check_is_fitted",
            "check_random_state",
            "fft",
            "get_namespace_and_device",
            "ifft",
            "np",
            "pairwise_kernels",
            "safe_sparse_dot",
            "sp",
            "validate_data",
            "warnings",
        ],
    ),
    (
        "kernel_ridge",
        &[
            "BaseEstimator",
            "Interval",
            "KernelRidge",
            "MultiOutputMixin",
            "PAIRWISE_KERNEL_FUNCTIONS",
            "Real",
            "RegressorMixin",
            "StrOptions",
            "check_is_fitted",
            "np",
            "pairwise_kernels",
            "validate_data",
        ],
    ),
    (
        "linear_model",
        &[
            "ARDRegression",
            "BayesianRidge",
            "ElasticNet",
            "ElasticNetCV",
            "GammaRegressor",
            "HuberRegressor",
            "Lars",
            "LarsCV",
            "Lasso",
            "LassoCV",
            "LassoLars",
            "LassoLarsCV",
            "LassoLarsIC",
            "LinearRegression",
            "LogisticRegression",
            "LogisticRegressionCV",
            "MultiTaskElasticNet",
            "MultiTaskElasticNetCV",
            "MultiTaskLasso",
            "MultiTaskLassoCV",
            "OrthogonalMatchingPursuit",
            "OrthogonalMatchingPursuitCV",
            "PassiveAggressiveClassifier",
            "PassiveAggressiveRegressor",
            "Perceptron",
            "PoissonRegressor",
            "QuantileRegressor",
            "RANSACRegressor",
            "Ridge",
            "RidgeCV",
            "RidgeClassifier",
            "RidgeClassifierCV",
            "SGDClassifier",
            "SGDOneClassSVM",
            "SGDRegressor",
            "TheilSenRegressor",
            "TweedieRegressor",
            "enet_path",
            "lars_path",
            "lars_path_gram",
            "lasso_path",
            "orthogonal_mp",
            "orthogonal_mp_gram",
            "ridge_regression",
        ],
    ),
    (
        "manifold",
        &[
            "ClassicalMDS",
            "Isomap",
            "LocallyLinearEmbedding",
            "MDS",
            "SpectralEmbedding",
            "TSNE",
            "locally_linear_embedding",
            "smacof",
            "spectral_embedding",
            "trustworthiness",
        ],
    ),
    (
        "metrics",
        &[
            "ConfusionMatrixDisplay",
            "DetCurveDisplay",
            "DistanceMetric",
            "PrecisionRecallDisplay",
            "PredictionErrorDisplay",
            "RocCurveDisplay",
            "accuracy_score",
            "adjusted_mutual_info_score",
            "adjusted_rand_score",
            "auc",
            "average_precision_score",
            "balanced_accuracy_score",
            "brier_score_loss",
            "calinski_harabasz_score",
            "check_scoring",
            "class_likelihood_ratios",
            "classification_report",
            "cluster",
            "cohen_kappa_score",
            "completeness_score",
            "confusion_matrix",
            "confusion_matrix_at_thresholds",
            "consensus_score",
            "coverage_error",
            "d2_absolute_error_score",
            "d2_brier_score",
            "d2_log_loss_score",
            "d2_pinball_score",
            "d2_tweedie_score",
            "davies_bouldin_score",
            "dcg_score",
            "det_curve",
            "euclidean_distances",
            "explained_variance_score",
            "f1_score",
            "fbeta_score",
            "fowlkes_mallows_score",
            "get_scorer",
            "get_scorer_names",
            "hamming_loss",
            "hinge_loss",
            "homogeneity_completeness_v_measure",
            "homogeneity_score",
            "jaccard_score",
            "label_ranking_average_precision_score",
            "label_ranking_loss",
            "log_loss",
            "make_scorer",
            "matthews_corrcoef",
            "max_error",
            "mean_absolute_error",
            "mean_absolute_percentage_error",
            "mean_gamma_deviance",
            "mean_pinball_loss",
            "mean_poisson_deviance",
            "mean_squared_error",
            "mean_squared_log_error",
            "mean_tweedie_deviance",
            "median_absolute_error",
            "metric_at_thresholds",
            "multilabel_confusion_matrix",
            "mutual_info_score",
            "nan_euclidean_distances",
            "ndcg_score",
            "normalized_mutual_info_score",
            "pair_confusion_matrix",
            "pairwise_distances",
            "pairwise_distances_argmin",
            "pairwise_distances_argmin_min",
            "pairwise_distances_chunked",
            "pairwise_kernels",
            "precision_recall_curve",
            "precision_recall_fscore_support",
            "precision_score",
            "r2_score",
            "rand_score",
            "recall_score",
            "roc_auc_score",
            "roc_curve",
            "root_mean_squared_error",
            "root_mean_squared_log_error",
            "silhouette_samples",
            "silhouette_score",
            "top_k_accuracy_score",
            "v_measure_score",
            "zero_one_loss",
        ],
    ),
    ("mixture", &["BayesianGaussianMixture", "GaussianMixture"]),
    (
        "model_selection",
        &[
            "BaseCrossValidator",
            "BaseShuffleSplit",
            "FixedThresholdClassifier",
            "GridSearchCV",
            "GroupKFold",
            "GroupShuffleSplit",
            "HalvingGridSearchCV",
            "HalvingRandomSearchCV",
            "KFold",
            "LearningCurveDisplay",
            "LeaveOneGroupOut",
            "LeaveOneOut",
            "LeavePGroupsOut",
            "LeavePOut",
            "ParameterGrid",
            "ParameterSampler",
            "PredefinedSplit",
            "RandomizedSearchCV",
            "RepeatedKFold",
            "RepeatedStratifiedKFold",
            "ShuffleSplit",
            "StratifiedGroupKFold",
            "StratifiedKFold",
            "StratifiedShuffleSplit",
            "TimeSeriesSplit",
            "TunedThresholdClassifierCV",
            "ValidationCurveDisplay",
            "check_cv",
            "cross_val_predict",
            "cross_val_score",
            "cross_validate",
            "learning_curve",
            "permutation_test_score",
            "train_test_split",
            "validation_curve",
        ],
    ),
    (
        "multiclass",
        &[
            "OneVsOneClassifier",
            "OneVsRestClassifier",
            "OutputCodeClassifier",
        ],
    ),
    (
        "multioutput",
        &[
            "ClassifierChain",
            "MultiOutputClassifier",
            "MultiOutputRegressor",
            "RegressorChain",
        ],
    ),
    (
        "naive_bayes",
        &[
            "BernoulliNB",
            "CategoricalNB",
            "ComplementNB",
            "GaussianNB",
            "MultinomialNB",
        ],
    ),
    (
        "neighbors",
        &[
            "BallTree",
            "KDTree",
            "KNeighborsClassifier",
            "KNeighborsRegressor",
            "KNeighborsTransformer",
            "KernelDensity",
            "LocalOutlierFactor",
            "NearestCentroid",
            "NearestNeighbors",
            "NeighborhoodComponentsAnalysis",
            "RadiusNeighborsClassifier",
            "RadiusNeighborsRegressor",
            "RadiusNeighborsTransformer",
            "VALID_METRICS",
            "VALID_METRICS_SPARSE",
            "kneighbors_graph",
            "radius_neighbors_graph",
            "sort_graph_by_row_values",
        ],
    ),
    (
        "neural_network",
        &["BernoulliRBM", "MLPClassifier", "MLPRegressor"],
    ),
    (
        "pipeline",
        &["FeatureUnion", "Pipeline", "make_pipeline", "make_union"],
    ),
    (
        "preprocessing",
        &[
            "Binarizer",
            "FunctionTransformer",
            "KBinsDiscretizer",
            "KernelCenterer",
            "LabelBinarizer",
            "LabelEncoder",
            "MaxAbsScaler",
            "MinMaxScaler",
            "MultiLabelBinarizer",
            "Normalizer",
            "OneHotEncoder",
            "OrdinalEncoder",
            "PolynomialFeatures",
            "PowerTransformer",
            "QuantileTransformer",
            "RobustScaler",
            "SplineTransformer",
            "StandardScaler",
            "TargetEncoder",
            "add_dummy_feature",
            "binarize",
            "label_binarize",
            "maxabs_scale",
            "minmax_scale",
            "normalize",
            "power_transform",
            "quantile_transform",
            "robust_scale",
            "scale",
        ],
    ),
    (
        "random_projection",
        &[
            "GaussianRandomProjection",
            "SparseRandomProjection",
            "johnson_lindenstrauss_min_dim",
        ],
    ),
    (
        "semi_supervised",
        &[
            "LabelPropagation",
            "LabelSpreading",
            "SelfTrainingClassifier",
        ],
    ),
    (
        "svm",
        &[
            "LinearSVC",
            "LinearSVR",
            "NuSVC",
            "NuSVR",
            "OneClassSVM",
            "SVC",
            "SVR",
            "l1_min_c",
        ],
    ),
    (
        "tree",
        &[
            "BaseDecisionTree",
            "DecisionTreeClassifier",
            "DecisionTreeRegressor",
            "ExtraTreeClassifier",
            "ExtraTreeRegressor",
            "export_graphviz",
            "export_text",
            "plot_tree",
        ],
    ),
    (
        "utils",
        &[
            "Bunch",
            "ClassifierTags",
            "DataConversionWarning",
            "InputTags",
            "RegressorTags",
            "Tags",
            "TargetTags",
            "TransformerTags",
            "_align_api_if_sparse",
            "_safe_indexing",
            "all_estimators",
            "as_float_array",
            "assert_all_finite",
            "check_X_y",
            "check_array",
            "check_consistent_length",
            "check_random_state",
            "check_scalar",
            "check_symmetric",
            "column_or_1d",
            "compute_class_weight",
            "compute_sample_weight",
            "deprecated",
            "estimator_html_repr",
            "gen_batches",
            "gen_even_slices",
            "get_tags",
            "indexable",
            "metadata_routing",
            "murmurhash3_32",
            "resample",
            "safe_mask",
            "safe_sqr",
            "shuffle",
        ],
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tables_are_sorted_for_binary_search() {
        for names in POSITIONAL_LIMITS.into_iter().chain([
            CURRENT_MODULES,
            HISTORICAL_MODULES,
            JOBLIB_EXPORTS,
        ]) {
            assert!(names.is_sorted());
        }
        assert!(PUBLIC_NAMES.is_sorted_by_key(|(package, _)| *package));
        for (package, names) in PUBLIC_NAMES {
            assert!(names.is_sorted(), "{package}");
        }
    }
}
