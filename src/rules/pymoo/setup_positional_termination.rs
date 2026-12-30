use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::{name_argument, pymoo_path};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/setup-positional-termination",
    name: "setup-positional-termination",
    pack: Pack::Pymoo,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass the termination to setup by keyword.",
};

/// Check a call such as `algorithm.setup(problem, ("n_gen", 200))`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Expr::Attribute(setup) = &*call.func else {
        return;
    };
    let arguments = &call.arguments;
    let [problem, termination, rest @ ..] = &*arguments.args else {
        return;
    };
    if setup.attr.as_str() != "setup"
        || problem.is_starred_expr()
        || !is_termination(checker, termination)
        || !checker.all_assignments_match(&setup.value, |value| is_new_algorithm(checker, value))
    {
        return;
    }
    let message = format!(
        "setup takes the termination by keyword since pymoo 0.6.0. A second positional argument \
         raises TypeError up to 0.6.1.5. Since 0.6.1.6 it is read as verbose, so the run prints \
         every generation and stops by the default termination. A run asked for 7 generations was \
         still going after 30. Write termination={}.",
        checker.slice(termination)
    );
    // A positional argument cannot follow a keyword, and a keyword cannot be repeated.
    let can_name = rest.is_empty()
        && arguments.find_keyword("termination").is_none()
        && !has_keyword_unpacking(arguments);
    let fix = can_name
        .then(|| name_argument(checker, arguments, termination, "termination"))
        .flatten()
        .map(Fix::unsafe_edit);
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

/// Match `("n_gen", 200)` and `get_termination(...)`.
fn is_termination(checker: &Checker<'_>, argument: &Expr) -> bool {
    match argument {
        Expr::Tuple(tuple) => matches!(
            tuple.elts.first(),
            Some(Expr::StringLiteral(_) | Expr::FString(_))
        ),
        Expr::Call(call) => pymoo_path(checker, &call.func)
            .is_some_and(|path| path.segments().last() == Some(&"get_termination")),
        _ => false,
    }
}

const ALGORITHM_CLASSES: &[&str] = &[
    "AGEMOEA",
    "AGEMOEA2",
    "BGA",
    "BIPOPCMAES",
    "BRKGA",
    "CMAES",
    "CMOPSO",
    "CTAEA",
    "DE",
    "DIRECT",
    "DNSGA2",
    "EPPSO",
    "ES",
    "G3PCX",
    "GA",
    "GDE3",
    "GDE32NN",
    "GDE3MNN",
    "GDE3PCD",
    "ISRES",
    "KGB",
    "MOEAD",
    "MOPSO_CD",
    "MixedVariableGA",
    "NRBO",
    "NSDE",
    "NSDER",
    "NSGA2",
    "NSGA3",
    "NelderMead",
    "NicheGA",
    "OmniOptimizer",
    "PINSGA2",
    "PSO",
    "ParallelMOEAD",
    "PatternSearch",
    "RNSGA2",
    "RNSGA3",
    "RVEA",
    "RandomSearch",
    "SMSEMOA",
    "SPEA2",
    "SRES",
    "SimpleCMAES",
    "UNSGA3",
];

fn is_new_algorithm(checker: &Checker<'_>, value: &Expr) -> bool {
    matches!(
        value,
        Expr::Call(call) if pymoo_path(checker, &call.func)
            .and_then(|path| path.segments().last().copied())
            .is_some_and(|class| ALGORITHM_CLASSES.contains(&class))
    )
}
