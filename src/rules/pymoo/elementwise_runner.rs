use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Stmt, StmtClassDef};
use ruff_python_semantic::BindingKind;
use ruff_text_size::Ranged;

use super::{ProblemBase, class_passes_keyword, has_unpacked_keywords, inherits, is_imported_from};
use crate::checker::Checker;
use crate::edits::{ensure_from_import, remove_keyword_argument};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/elementwise-runner",
    name: "elementwise-runner",
    pack: Pack::Pymoo,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass a runner that pymoo can call to a problem that calls it.",
};

const WRAPPER: &str = "StarmapParallelization";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(keyword) = call.arguments.find_keyword("elementwise_runner") else {
        return;
    };
    if matches!(&keyword.value, Expr::Attribute(starmap) if starmap.attr.as_str() == "starmap") {
        let (variant, home) = super::runner_variant(checker, &RULE);
        let message = format!(
            "elementwise_runner is called as runner(f, X), and a bare starmap raises TypeError, \
             \"ElementwiseEvaluationFunction.__call__() takes 2 positional arguments but 3 were \
             given\". Wrap it, as in elementwise_runner=StarmapParallelization({}), with \
             StarmapParallelization from {home}.",
            checker.slice(&keyword.value)
        );
        let fix = if checker.config().targets.before("pymoo", "0.6.1.6") {
            None
        } else {
            wrap_starmap(checker, &keyword.value)
        };
        checker.report_full(variant, RULE.severity, keyword.range(), message, fix);
    }
    if call.arguments.find_keyword("elementwise").is_none()
        && !has_unpacked_keywords(&call.arguments)
        && let Some(class) = local_class(checker, &call.func)
        && inherits(checker, class, ProblemBase::Problem)
        && !class_passes_keyword(class, |kw| kw.arg.as_deref() == Some("elementwise"))
    {
        let message = format!(
            "{} inherits from Problem, which evaluates the whole population in one call and never \
             calls elementwise_runner. In 3 generations the runner was called 0 times. Inherit \
             from ElementwiseProblem, whose _evaluate gets one solution, to use the runner.",
            class.name
        );
        let fix =
            remove_keyword_argument(&call.arguments, keyword, checker.tokens(), checker.source())
                .map(Fix::unsafe_edit);
        checker.report_full(&RULE, RULE.severity, keyword.range(), message, fix);
    }
}

fn wrap_starmap(checker: &Checker<'_>, starmap: &Expr) -> Option<Fix> {
    let import = if checker.semantic().is_available(WRAPPER) {
        Some(ensure_from_import(
            checker,
            "pymoo.parallelization",
            WRAPPER,
        )?)
    } else if is_imported_from(checker, WRAPPER, |module| {
        matches!(
            module,
            ["pymoo", "parallelization", ..] | ["pymoo", "core", "problem"]
        )
    }) {
        None
    } else {
        return None;
    };
    let wrapped = format!("{WRAPPER}({})", checker.slice(starmap));
    Some(Fix::unsafe_edits(
        Edit::range_replacement(wrapped, starmap.range()),
        import,
    ))
}

/// Resolve a called name to the class statement that this file binds it to.
fn local_class<'a>(checker: &Checker<'a>, function: &Expr) -> Option<&'a StmtClassDef> {
    let semantic = checker.semantic();
    let binding = semantic.binding(semantic.resolve_name(function.as_name_expr()?)?);
    match (&binding.kind, binding.statement(semantic)?) {
        (BindingKind::ClassDefinition(_), Stmt::ClassDef(class)) => Some(class),
        _ => None,
    }
}
