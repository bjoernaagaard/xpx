use super::{has_call, method};
use crate::checker::Checker;
use crate::edits::append_keyword;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;
use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_python_semantic::{BindingKind, Imported};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/missing-random-state",
    name: "missing-random-state",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Set random_state for reproducible splits and estimator results.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if call.arguments.find_keyword("random_state").is_some()
        || has_keyword_unpacking(&call.arguments)
    {
        return;
    }
    let Some(path) = checker.semantic().resolve_qualified_name(&call.func) else {
        return;
    };
    let ["sklearn", .., name] = path.segments() else {
        return;
    };
    if !randomized(checker, call, name)
        || !checker.resolves_unambiguously_to_module(&call.func, "sklearn")
        || has_call(checker.module_body(), |c| seeds(checker, c))
    {
        return;
    }
    let fix = append_keyword(checker, &call.arguments, "random_state=0").map(Fix::unsafe_edit);
    let reason = if name.starts_with("HistGradientBoosting")
        && call.arguments.find_keyword("early_stopping").is_none()
    {
        "With more than 10,000 rows, automatic early stopping holds out a random validation set."
    } else {
        "Results can change between runs."
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        format!("{reason} Set random_state on {name} for reproducible results."),
        fix,
    );
}

fn randomized(checker: &Checker<'_>, call: &ExprCall, name: &str) -> bool {
    let keyword = |key: &str| call.arguments.find_keyword(key).map(|k| &k.value);
    let enabled = |key| matches!(keyword(key),Some(Expr::BooleanLiteral(b)) if b.value);
    let parent = checker.semantic().current_expression_parent();
    let inspecting = matches!(parent,Some(Expr::Attribute(a)) if a.attr.as_str()=="get_params");
    let type_check = matches!(parent,Some(Expr::Call(c)) if checker.semantic().match_builtin_expr(&c.func,"isinstance"));
    match name {
        "train_test_split" => {
            keyword("shuffle").is_none()
                && !matches!(checker.semantic().current_statement(),Stmt::Expr(e) if e.value.range()==call.range())
        }
        "KFold" | "StratifiedKFold" | "GroupKFold" | "StratifiedGroupKFold" => {
            enabled("shuffle") && !call.arguments.args.iter().any(Expr::is_starred_expr)
        }
        _ if type_check => false,
        "TSNE" => {
            matches!(keyword("init"),Some(Expr::StringLiteral(s)) if s.value.to_str()=="random")
        }
        "SVC" => enabled("probability"),
        "HistGradientBoostingClassifier" | "HistGradientBoostingRegressor" => {
            enabled("early_stopping") || (!inspecting && keyword("early_stopping").is_none())
        }
        "GaussianMixture" | "BayesianGaussianMixture" => {
            keyword("n_components").is_some_and(|v| checker.slice(v) != "1")
        }
        _ => !inspecting && stochastic_estimator(name),
    }
}

fn stochastic_estimator(name: &str) -> bool {
    matches!(
        name,
        "RandomForestClassifier"
            | "RandomForestRegressor"
            | "ExtraTreeClassifier"
            | "ExtraTreeRegressor"
            | "ExtraTreesClassifier"
            | "ExtraTreesRegressor"
            | "BaggingClassifier"
            | "BaggingRegressor"
            | "GradientBoostingClassifier"
            | "GradientBoostingRegressor"
            | "AdaBoostRegressor"
            | "IsolationForest"
            | "RandomTreesEmbedding"
            | "DecisionTreeClassifier"
            | "DecisionTreeRegressor"
            | "KMeans"
            | "MiniBatchKMeans"
            | "SpectralClustering"
            | "AffinityPropagation"
            | "MLPClassifier"
            | "MLPRegressor"
            | "SGDClassifier"
            | "SGDRegressor"
            | "SGDOneClassSVM"
            | "TruncatedSVD"
            | "NMF"
            | "LatentDirichletAllocation"
            | "FastICA"
            | "MiniBatchDictionaryLearning"
            | "MDS"
            | "SpectralEmbedding"
            | "Nystroem"
            | "RBFSampler"
            | "SparseRandomProjection"
            | "GaussianRandomProjection"
            | "ShuffleSplit"
            | "StratifiedShuffleSplit"
            | "RepeatedKFold"
            | "RepeatedStratifiedKFold"
    )
}

fn seeds(checker: &Checker<'_>, call: &ExprCall) -> bool {
    if method(call) == Some("seed") {
        return is_numpy_random_seed_call(checker, call);
    }
    if method(call) == Some("seed_everything") {
        return true;
    }
    let Expr::Name(n) = &*call.func else {
        return false;
    };
    let name = n.id.as_str();
    if !(((name.starts_with("set_") || name.starts_with("fix_")) && name.ends_with("seed"))
        || name
            .strip_prefix("seed_")
            .is_some_and(|suffix| !suffix.is_empty()))
    {
        return false;
    }
    let semantic = checker.semantic();
    if semantic.resolve_name(n).is_some_and(|id| {
        matches!(
            semantic.binding(id).kind,
            BindingKind::FunctionDefinition(_)
        )
    }) {
        return false;
    }
    !semantic
        .resolve_qualified_name(&call.func)
        .is_some_and(|q| matches!(q.segments(), ["tensorflow" | "torch" | "random", ..]))
}

/// Resolve `np.random.seed(...)` / `random.seed(...)` in the call's own binding scope
/// so shadowing `np` inside another function does not mask a module-level seed.
fn is_numpy_random_seed_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let Expr::Attribute(seed_attr) = &*call.func else {
        return false;
    };
    let semantic = checker.semantic();
    let (root_name, expected_segments): (&ruff_python_ast::ExprName, &[&str]) =
        match &*seed_attr.value {
            Expr::Attribute(mid) if mid.attr.as_str() == "random" => {
                let Expr::Name(n) = &*mid.value else {
                    return false;
                };
                (n, &["numpy"])
            }
            Expr::Name(n) => (n, &["numpy", "random"]),
            _ => return false,
        };
    let Some(bid) = semantic.resolve_name(root_name) else {
        return false;
    };
    let binding = semantic.binding(bid);
    let scope = &semantic.scopes[binding.scope];
    !scope.uses_star_imports()
        && scope.get_all(root_name.id.as_str()).all(|id| {
            semantic.rebinding_scopes(id).is_none()
                && semantic
                    .binding(id)
                    .as_any_import()
                    .is_some_and(|imp| imp.qualified_name().segments() == expected_segments)
        })
}
