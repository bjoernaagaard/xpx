use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/rng-keyword",
    name: "rng-keyword",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use rng= for SciPy functions that support it since 1.15.",
};

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{ExprCall, Stmt};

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
    let fix = kw
        .arg
        .as_ref()
        .filter(|_| call.arguments.find_keyword("rng").is_none())
        .map(|arg| Fix::unsafe_edit(Edit::range_replacement("rng".into(), arg.range())));
    let function = checker.slice(&*call.func);
    checker.report_full(&RULE,RULE.severity,kw.range(),format!("{function} takes rng= since SciPy 1.15. Use rng= instead of {key}= for new code. Switching to rng= can change the random stream, especially with an integer seed. Keep {key}= for compatibility with older SciPy versions."),fix);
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
        .any(|stmt| matches!(stmt,Stmt::If(branch) if version(checker.slice(&*branch.test))))
        || semantic
            .current_expressions()
            .any(|expr| expr.is_if_expr() && version(checker.slice(expr)))
}
