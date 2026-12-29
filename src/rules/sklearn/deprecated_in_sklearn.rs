use super::{compatibility, has_trivia, has_unpacking, import_member, no_penalty, remove, string};
use crate::checker::Checker;
use crate::edits::is_scalar_literal;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::append_keyword;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    Expr, ExprAttribute, ExprCall, ExprContext, Keyword, Number, StmtImportFrom, UnaryOp,
};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/deprecated-in-sklearn",
    name: "deprecated-in-sklearn",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Update deprecated scikit-learn constructors, parameters and helpers.",
};

const CUMSUM: &str = "stable_cumsum is deprecated since scikit-learn 1.8 and removed in 1.10. Use np.cumulative_sum with the desired dtype.";

pub fn check_import(checker: &mut Checker<'_>, import: &StmtImportFrom) {
    if import.level == 0
        && import.module.as_deref() == Some("sklearn.utils.extmath")
        && import
            .names
            .iter()
            .any(|a| a.name.as_str() == "stable_cumsum")
    {
        checker.report(RULE.since("1.8"), import.range(), CUMSUM);
    }
}

pub fn check_attribute(checker: &mut Checker<'_>, a: &ExprAttribute) {
    if a.ctx == ExprContext::Load && matches!(a.attr.as_str(), "probA_" | "probB_") {
        checker.report(
            RULE.since("1.9"),
            a.range(),
            "SVM probability attributes are deprecated since 1.9 and removed in 1.11. Read the calibrators of CalibratedClassifierCV instead.",
        );
    }
}

pub fn check_call(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(name) = checker.semantic().resolve_qualified_name(&call.func) else {
        return;
    };
    if name.segments().first() != Some(&"sklearn")
        || !checker.resolves_unambiguously_to_module(&call.func, "sklearn")
    {
        return;
    }
    let args = &call.arguments;
    match name.segments() {
        ["sklearn", "svm", "SVC" | "NuSVC"] => svm(checker, call),
        ["sklearn", "linear_model", "LogisticRegression"] => logistic(checker, call),
        ["sklearn", "linear_model", "LogisticRegressionCV"] => logistic_cv(checker, call),
        [
            "sklearn",
            "ensemble",
            "RandomForestRegressor" | "ExtraTreesRegressor",
        ]
        | [
            "sklearn",
            "tree",
            "DecisionTreeRegressor" | "ExtraTreeRegressor",
        ] => {
            if let Some(kw) = args.find_keyword("criterion")
                && string(kw) == Some("friedman_mse")
            {
                let fix = (checker.can_insert_quoted_string()
                    && !checker
                        .indexer()
                        .comment_ranges()
                        .intersects(kw.value.range()))
                .then(|| {
                    Fix::safe_edit(Edit::range_replacement(
                        "\"squared_error\"".into(),
                        kw.value.range(),
                    ))
                });
                checker.report_full(
                    RULE.since("1.9").replacement(&[1, 9]),
                    RULE.severity,
                    kw.value.range(),
                    "friedman_mse is deprecated since 1.9 and removed in 1.11. Use squared_error.",
                    fix,
                );
            }
        }
        [
            "sklearn",
            "ensemble",
            "GradientBoostingClassifier" | "GradientBoostingRegressor",
        ] => {
            if let Some(kw) = args.find_keyword("criterion") {
                let pure = !has_unpacking(call) && is_scalar_literal(&kw.value);
                let fix = remove(checker, call, kw).map(|edit| {
                    if pure {
                        Fix::safe_edit(edit)
                    } else {
                        Fix::unsafe_edit(edit)
                    }
                });
                checker.report_full(
                    RULE.since("1.9").replacement(&[1, 9]),
                    RULE.severity,
                    call.range(),
                    "GradientBoosting ignores criterion since 1.9 and removes it in 1.11. Drop it.",
                    fix,
                );
            }
        }
        [
            "sklearn",
            "linear_model",
            kind @ ("PassiveAggressiveClassifier" | "PassiveAggressiveRegressor"),
        ] => passive(checker, call, kind),
        ["sklearn", "preprocessing", "TargetEncoder"]
            if args.find_keyword("shuffle").is_some()
                || args.find_keyword("random_state").is_some() =>
        {
            checker.report(
                RULE.since("1.9"),
                call.range(),
                "TargetEncoder removes shuffle and random_state in 1.11. Since 1.9, pass a splitter such as KFold(5, shuffle=True, random_state=0) as cv.",
            );
        }
        ["sklearn", "manifold", "MDS"] => mds(checker, call),
        ["sklearn", "cluster", "HDBSCAN"]
            if args.find_keyword("copy").is_none() && !has_unpacking(call) =>
        {
            let fix = append_keyword(checker, args, "copy=False").map(Fix::unsafe_edit);
            checker.report_full(
                RULE.since("1.8"),
                RULE.severity,
                call.range(),
                "HDBSCAN changes the default copy to True in 1.10. Specify copy=False to retain current behavior.",
                fix,
            );
        }
        ["sklearn", "linear_model", "lasso_path" | "enet_path"] => alphas(checker, call),
        [
            "sklearn",
            "linear_model",
            "SGDClassifier" | "SGDRegressor" | "SGDOneClassSVM",
        ] => {
            if let Some(kw) = args.find_keyword("power_t")
                && matches!(&kw.value,Expr::UnaryOp(u) if u.op==UnaryOp::USub)
            {
                checker.report(
                    RULE.since("1.8"),
                    kw.range(),
                    "Negative power_t is deprecated since 1.8 and raises in 1.10. Use a nonnegative value.",
                );
            }
        }
        ["sklearn", "utils", "extmath", "stable_cumsum"] if call.func.is_attribute_expr() => {
            checker.report(RULE.since("1.8"), call.range(), CUMSUM);
        }
        _ => {}
    }
}

fn svm(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(kw) = call.arguments.find_keyword("probability") else {
        return;
    };
    let (message, fix) = match &kw.value {
        Expr::BooleanLiteral(b) if !b.value => {
            if has_unpacking(call) {
                return;
            }
            (
                "Drop probability=False, the default.",
                remove(checker, call, kw).map(Fix::safe_edit),
            )
        }
        _ if compatibility(checker, &["TypeError", "ValueError"], false) => return,
        value => {
            let fix = value
                .is_boolean_literal_expr()
                .then(|| calibrate(checker, call))
                .flatten();
            (
                "Wrap the SVM in CalibratedClassifierCV with ensemble=False for probabilities.",
                fix,
            )
        }
    };
    checker.report_full(
        RULE.since("1.9"),
        RULE.severity,
        call.range(),
        format!("SVM probability is deprecated since 1.9 and removed in 1.11. {message}"),
        fix,
    );
}

fn calibrate(checker: &Checker<'_>, call: &ExprCall) -> Option<Fix> {
    if has_trivia(checker, call) || !call.arguments.args.is_empty() {
        return None;
    }
    let imports = import_member(
        checker,
        "sklearn.calibration",
        "CalibratedClassifierCV",
        call.start(),
    )?;
    let kept = call
        .arguments
        .keywords
        .iter()
        .filter(|k| !matches!(k.arg.as_deref(), Some("probability" | "random_state")))
        .map(|k| checker.slice(k))
        .collect::<Vec<_>>()
        .join(", ");
    let replacement = format!(
        "CalibratedClassifierCV({}({kept}), ensemble=False)",
        checker.slice(&*call.func)
    );
    Some(Fix::unsafe_edits(
        Edit::range_replacement(replacement, call.range()),
        imports,
    ))
}

fn logistic(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    let ratio = args.find_keyword("l1_ratio");
    if let Some(kw) = args.find_keyword("penalty") {
        penalty(checker, call, kw, ratio);
    } else if let Some(kw) = ratio
        && kw.value.is_none_literal_expr()
        && !has_unpacking(call)
    {
        checker.report_with_fix(
            RULE.since("1.8"),
            kw.range(),
            "l1_ratio=None is deprecated since 1.8 and raises in 1.10. Write l1_ratio=0.",
            Fix::unsafe_edit(Edit::range_replacement("0".into(), kw.value.range())),
        );
    }
    if let Some(kw) = args.find_keyword("n_jobs")
        && !kw.value.is_none_literal_expr()
    {
        let pure = !has_unpacking(call) && is_scalar_literal(&kw.value);
        let fix = remove(checker, call, kw).map(|edit| {
            if pure {
                Fix::safe_edit(edit)
            } else {
                Fix::unsafe_edit(edit)
            }
        });
        checker.report_full(
            RULE.since("1.8").replacement(&[1, 8]),
            RULE.severity,
            call.range(),
            "LogisticRegression ignores n_jobs since 1.8 and removes it in 1.10. Drop it.",
            fix,
        );
    }
}

fn penalty(checker: &mut Checker<'_>, call: &ExprCall, kw: &Keyword, ratio: Option<&Keyword>) {
    let direct = ratio.is_none() && !has_unpacking(call);
    let mut range = kw.range();
    // The replacement penalty semantics require sklearn 1.8.
    let fraction = ratio.is_some_and(|k| {
        let Expr::NumberLiteral(n) = &k.value else {
            return false;
        };
        matches!(n.value, Number::Float(v) if v > 0.0 && v < 1.0)
    });
    let fix = match string(kw) {
        Some("none") => return,
        Some("l2") if direct => {
            range = call.range();
            remove(checker, call, kw).map(Fix::unsafe_edit)
        }
        Some("l1") if direct => Some(Fix::unsafe_edit(Edit::range_replacement(
            "l1_ratio=1".into(),
            kw.range(),
        ))),
        Some("elasticnet") if !has_unpacking(call) && fraction => {
            range = call.range();
            remove(checker, call, kw).map(Fix::safe_edit)
        }
        None if kw.value.is_none_literal_expr()
            && direct
            && call.arguments.find_keyword("C").is_none() =>
        {
            no_penalty(checker, kw)
        }
        _ => None,
    };
    checker.report_full(
        RULE.since("1.8").replacement(&[1, 8]),
        RULE.severity,
        range,
        "LogisticRegression removes penalty in 1.10. Since 1.8, set l1_ratio to 0 for L2, 1 for L1 or a fraction for elasticnet. Use C=np.inf for no penalty.",
        fix,
    );
}

fn logistic_cv(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    let penalty = args.find_keyword("penalty");
    let keys = ["l1_ratios", "scoring", "use_legacy_attributes"];
    if let Some(kw) = penalty {
        let fix = if !has_unpacking(call) && args.find_keyword("l1_ratios").is_none() {
            match string(kw) {
                Some("l1") => Some("l1_ratios=(1,)"),
                Some("l2") => Some("l1_ratios=(0,)"),
                _ => None,
            }
            .map(|new| Fix::unsafe_edit(Edit::range_replacement(new.into(), kw.range())))
        } else {
            None
        };
        checker.report_full(
            RULE.since("1.8"),
            RULE.severity,
            kw.range(),
            "LogisticRegressionCV removes penalty in 1.10. Since 1.8 use l1_ratios=(0,) for L2 or (1,) for L1.",
            fix,
        );
    }
    if has_unpacking(call) || keys.iter().all(|k| args.find_keyword(k).is_some()) {
        return;
    }
    let fix = if penalty.is_none() && keys.iter().all(|k| args.find_keyword(k).is_none()) {
        append_keyword(
            checker,
            args,
            r#"l1_ratios=(0,), scoring="accuracy", use_legacy_attributes=True"#,
        )
        .map(Fix::unsafe_edit)
    } else {
        None
    };
    checker.report_full(
        RULE.since("1.9"),
        RULE.severity,
        call.range(),
        "From 1.9, set l1_ratios, scoring and use_legacy_attributes explicitly. Their defaults change in 1.10 and 1.11.",
        fix,
    );
}

fn passive(checker: &mut Checker<'_>, call: &ExprCall, kind: &str) {
    let (new, loss) = if kind == "PassiveAggressiveClassifier" {
        ("SGDClassifier", "hinge")
    } else {
        ("SGDRegressor", "epsilon_insensitive")
    };
    let params = format!(r#"loss="{loss}", penalty=None, learning_rate="pa1", eta0=1.0"#);
    let fix = passive_fix(checker, call, new, &params);
    checker.report_full(
        RULE.since("1.8"),
        RULE.severity,
        call.range(),
        format!("{kind} is deprecated since 1.8 and removed in 1.10. Use {new}({params})."),
        fix,
    );
}

fn passive_fix(checker: &Checker<'_>, call: &ExprCall, new: &str, params: &str) -> Option<Fix> {
    let args = &call.arguments;
    if !args.args.is_empty()
        || has_unpacking(call)
        || ["C", "loss", "penalty", "learning_rate", "eta0"]
            .iter()
            .any(|key| args.find_keyword(key).is_some())
    {
        return None;
    }
    let append = append_keyword(checker, args, params)?;
    if let Expr::Attribute(attr) = &*call.func {
        return Some(Fix::unsafe_edits(
            Edit::range_replacement(new.into(), attr.attr.range()),
            [append],
        ));
    }
    let import = import_member(checker, "sklearn.linear_model", new, call.start())?;
    Some(Fix::unsafe_edits(
        Edit::range_replacement(new.into(), call.func.range()),
        import.chain([append]),
    ))
}

fn mds(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    if let Some(kw) = args.find_keyword("dissimilarity")
        && args.find_keyword("metric").is_none()
        && let Some(name) = &kw.arg
    {
        let edit = Edit::range_replacement("metric".into(), name.range());
        let fix = if has_unpacking(call) {
            Fix::unsafe_edit(edit)
        } else {
            Fix::safe_edit(edit)
        };
        checker.report_with_fix(
            RULE.since("1.8").replacement(&[1, 8]),
            name.range(),
            "MDS renamed dissimilarity to metric in 1.8 and removes the old name in 1.10.",
            fix,
        );
    }
    if let Some(kw) = args.find_keyword("metric")
        && kw.value.is_boolean_literal_expr()
        && args.find_keyword("metric_mds").is_none()
        && let Some(name) = &kw.arg
    {
        let edit = Edit::range_replacement("metric_mds".into(), name.range());
        let fix = if has_unpacking(call) {
            Fix::unsafe_edit(edit)
        } else {
            Fix::safe_edit(edit)
        };
        checker.report_with_fix(
            RULE.since("1.8").replacement(&[1, 8]),
            name.range(),
            "MDS renamed the boolean metric to metric_mds in 1.8 and removes the old form in 1.10.",
            fix,
        );
    }
    if !has_unpacking(call) && args.find_keyword("init").is_none() {
        // `MDS()` changes its default `init` from `"random"` to `"classical_mds"` in scikit-learn
        // 1.10, so inserting `init="random"` changes behavior on 1.10+ unless `<1.10` is also
        // guaranteed; keep this insertion conservatively `Unsafe`.
        let fix = append_keyword(checker, args, "init=\"random\"").map(Fix::unsafe_edit);
        checker.report_full(
            RULE.since("1.8"),
            RULE.severity,
            call.range(),
            "MDS changes its default initialization in 1.10. On 1.8 and later specify init=\"random\" to retain current behavior.",
            fix,
        );
    }
}

fn alphas(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    let alphas = args.find_keyword("alphas");
    let Some(count) = args.find_keyword("n_alphas") else {
        if let Some(kw) = alphas
            && kw.value.is_none_literal_expr()
            && !has_unpacking(call)
        {
            // Unlike `LassoCV` (1.7), `lasso_path`/`enet_path` only accept integer `alphas=` in 1.9+.
            let fix = Fix::safe_edit(Edit::range_replacement("100".into(), kw.value.range()));
            checker.report_with_fix(
                RULE.since("1.9").replacement(&[1, 9]),
                kw.range(),
                "alphas=None is deprecated since 1.9 and removed in 1.11. Use alphas=100.",
                fix,
            );
        }
        return;
    };
    let Some(name) = &count.arg else { return };
    let rename = Edit::range_replacement("alphas".into(), name.range());
    let mut range = name.range();
    let (advice, fix) = match alphas {
        None => {
            let fix = if has_unpacking(call) {
                Fix::unsafe_edit(rename)
            } else {
                Fix::safe_edit(rename)
            };
            (
                "Use alphas for the count on scikit-learn 1.9 and later.",
                Some(fix),
            )
        }
        Some(kw) if kw.value.is_none_literal_expr() && !has_unpacking(call) => {
            let fix = if has_trivia(checker, call) {
                range = count.range();
                None
            } else {
                range = call.range();
                remove(checker, call, kw).map(|drop| Fix::safe_edits(rename, [drop]))
            };
            ("Drop alphas=None and rename n_alphas to alphas.", fix)
        }
        Some(_) => {
            range = count.range();
            (
                "Pass only alphas.",
                remove(checker, call, count).map(Fix::unsafe_edit),
            )
        }
    };
    checker.report_full(
        RULE.since("1.9").replacement(&[1, 9]),
        RULE.severity,
        range,
        format!("n_alphas is deprecated since 1.9 and removed in 1.11. {advice}"),
        fix,
    );
}
