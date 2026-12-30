use ruff_diagnostics::Fix;
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::helpers::any_over_body;
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::append_keyword;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::{BOOTSTRAPS, COMPARISONS, Callee, DISTRIBUTIONS, is_arch_model};
use crate::rules::{has_keyword_unpacking, is_option, keyword_value, last_identifier};

pub static RULE: RuleMeta = RuleMeta {
    id: "arch/arch-unseeded-draws",
    name: "arch-unseeded-draws",
    pack: Pack::Arch,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Seed `arch` bootstraps, comparison tests, forecasts and simulations.",
};

const SIMULATION_MESSAGE: &str = "forecast with method=\"simulation\" draws from a new seed on every run. Two calls gave 2.671 and 2.601 for the same step on arch 9.0.0, and np.random.seed did not change that. Give the model a seeded distribution, such as Normal(seed=0), or pass a seeded rng.";
const BOOTSTRAP_MESSAGE: &str = "forecast with method=\"bootstrap\" draws from a new seed on every run. Two calls gave 2.587 and 2.578 for the same step on arch 9.0.0, and np.random.seed did not change that. Pass random_state=np.random.RandomState(0), which gave the same forecast twice.";
const SIMULATE_MESSAGE: &str = "simulate draws from a new seed on every run, so the simulated series changes from run to run, and np.random.seed does not reach it. Give the model a seeded distribution, such as Normal(seed=0), which arch takes since 5.0.";

pub(super) fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, callee: Callee<'a>) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    match callee {
        Callee::Arch(name) if BOOTSTRAPS.contains(&name) => {
            if call.arguments.find_keyword("random_state").is_none()
                && !is_class_base(checker, call)
            {
                check_constructor(
                    checker,
                    call,
                    "draws its samples from a new seed on every run, so the intervals and variances change",
                );
            }
        }
        Callee::Arch(name) if COMPARISONS.contains(&name) => check_constructor(
            checker,
            call,
            "runs a bootstrap from a new seed on every run, so the p-values change",
        ),
        Callee::Method {
            name: "forecast", ..
        } => check_forecast(checker, call),
        Callee::Method {
            name: "simulate",
            receiver,
        } if is_arch_model(checker, receiver) && !has_seeded_distribution(checker) => {
            checker.report(&RULE, call.range(), SIMULATE_MESSAGE);
        }
        _ => {}
    }
}

fn check_constructor(checker: &mut Checker<'_>, call: &ExprCall, effect: &str) {
    if call.arguments.find_keyword("seed").is_some()
        || has_keyword_unpacking(&call.arguments)
        || is_seeded_later(checker, call)
    {
        return;
    }
    let message = format!(
        "{} {effect} from run to run, and np.random.seed does not reach it. Pass seed, which arch takes since 5.0.",
        checker.slice(&*call.func),
    );
    let fix = append_keyword(checker, &call.arguments, "seed=0").map(Fix::unsafe_edit);
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

fn check_forecast(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(method) = keyword_value(call, "method") else {
        return;
    };
    if has_keyword_unpacking(&call.arguments)
        || call.arguments.find_keyword("rng").is_some()
        || call.arguments.find_keyword("random_state").is_some()
    {
        return;
    }
    if is_option(method, &["bootstrap"]) {
        checker.report(&RULE, call.range(), BOOTSTRAP_MESSAGE);
    } else if is_option(method, &["simulation"]) && !has_seeded_distribution(checker) {
        checker.report(&RULE, call.range(), SIMULATION_MESSAGE);
    }
}

fn is_class_base(checker: &Checker<'_>, call: &ExprCall) -> bool {
    matches!(checker.semantic().current_statement(), Stmt::ClassDef(class)
        if class.arguments.as_ref().is_some_and(|bases| bases.range().contains_range(call.range())))
}

/// Returns `true` if the file calls `seed` on the variable that `call` is assigned to, or assigns
/// its `state` or `generator`.
fn is_seeded_later(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let is_call = |value: &Expr| matches!(value, Expr::Call(value) if std::ptr::eq(value, call));
    let targets = match checker.semantic().current_statement() {
        Stmt::Assign(assign) if is_call(&assign.value) => assign.targets.as_slice(),
        Stmt::AnnAssign(assign) if assign.value.as_deref().is_some_and(is_call) => {
            std::slice::from_ref(assign.target.as_ref())
        }
        _ => return false,
    };
    let is_target = |object: &Expr| {
        targets
            .iter()
            .any(|target| ComparableExpr::from(target) == ComparableExpr::from(object))
    };
    any_over_body(checker.module_body(), |expr| match expr {
        Expr::Call(call) => {
            matches!(call.func.as_ref(), Expr::Attribute(func)
                if func.attr.as_str() == "seed" && is_target(&func.value))
        }
        Expr::Attribute(attr) => {
            attr.ctx.is_store()
                && matches!(attr.attr.as_str(), "state" | "generator")
                && is_target(&attr.value)
        }
        _ => false,
    })
}

/// Returns `true` if any call in the file builds a distribution with `seed=`. A pattern cannot see
/// which model gets it.
fn has_seeded_distribution(checker: &Checker<'_>) -> bool {
    let is_distribution = |func: &Expr| {
        last_identifier(func).is_some_and(|name| DISTRIBUTIONS.contains(&name))
            || checker
                .semantic()
                .resolve_qualified_name(func)
                .is_some_and(|name| {
                    matches!(name.segments(), ["arch", .., name] if DISTRIBUTIONS.contains(name))
                })
    };
    any_over_body(checker.module_body(), |expr| {
        matches!(expr, Expr::Call(call)
            if call.arguments.find_keyword("seed").is_some() && is_distribution(&call.func))
    })
}
