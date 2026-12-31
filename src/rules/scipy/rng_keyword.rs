use ruff_python_ast::{ExprCall, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/rng-keyword",
    name: "rng-keyword",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Prefer rng= for new code in SciPy functions that support it since 1.15.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, path: &[&str]) {
    let key = match path {
        ["sparse", "random" | "rand" | "random_array"]
        | ["sparse", "linalg", "svds"]
        | [
            "stats",
            "goodness_of_fit" | "sobol_indices" | "dunnett" | "bootstrap" | "permutation_test"
            | "PermutationMethod" | "BootstrapMethod",
        ]
        | ["interpolate", "BarycentricInterpolator"]
        | ["spatial", "transform", "Rotation", "random"] => "random_state",
        ["cluster", "vq", "kmeans" | "kmeans2"]
        | ["linalg", "clarkson_woodruff_transform"]
        | [
            "optimize",
            "basinhopping" | "dual_annealing" | "check_grad" | "differential_evolution",
        ]
        | ["spatial", "distance", "directed_hausdorff"]
        | [
            "stats",
            "qmc",
            "Halton"
            | "LatinHypercube"
            | "Sobol"
            | "PoissonDisk"
            | "MultivariateNormalQMC"
            | "MultinomialQMC",
        ] => "seed",
        _ => return,
    };
    let Some(kw) = call.arguments.find_keyword(key) else {
        return;
    };
    if version_guard(checker) {
        return;
    }
    let message = if call.arguments.find_keyword("rng").is_some() {
        format!(
            "Both {key}= and rng= are present. Choose the stream you intend; do not rename {key}= to a second rng=."
        )
    } else {
        let function = checker.slice(&*call.func);
        format!(
            "{function} accepts rng= for new code. Keep {key}= to reproduce an existing stream or support older SciPy. Renaming it can change samples or reject a RandomState."
        )
    };
    checker.report(&RULE, kw.range(), message);
}

fn version_guard(checker: &Checker<'_>) -> bool {
    let version = |text: &str| {
        super::mentions_version(text)
            || text.contains("sp_base_version")
            || text.contains("NumpyVersion")
    };
    let semantic = checker.semantic();
    semantic
        .current_statements()
        .any(|stmt| matches!(stmt, Stmt::If(branch) if version(checker.slice(&*branch.test))))
        || semantic
            .current_expressions()
            .any(|expr| expr.is_if_expr() && version(checker.slice(expr)))
}
