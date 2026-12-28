use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, helpers::any_over_expr};
use ruff_text_size::Ranged;

use super::{has_comment, resolves_to};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/clock-seed",
    name: "clock-seed",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Let NumPy choose operating-system entropy instead of seeding from the clock.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let args = &call.arguments;
    if args.len() != 1
        || !resolves_to(checker, &call.func, "numpy")
        || !checker
            .semantic()
            .matches_qualified_name(&call.func, &["numpy", "random", name])
    {
        return;
    }
    let Some(seed) = args
        .args
        .first()
        .or_else(|| args.keywords.first().map(|kw| &kw.value))
    else {
        return;
    };
    if !any_over_expr(
        seed,
        |e| matches!(e,Expr::Call(c) if clock(checker,&c.func)),
    ) {
        return;
    }
    let advice = match name {
        "seed" => {
            "Create a default_rng() once and draw from it instead of seeding the global generator."
        }
        "default_rng" => {
            "Call default_rng() and log rng.bit_generator.seed_seq.entropy for reproducibility."
        }
        "SeedSequence" => "Call SeedSequence() and log its entropy attribute for reproducibility.",
        _ => "Call RandomState() to draw entropy from the operating system.",
    };
    let fix = (name != "seed" && !has_comment(checker, args))
        .then(|| Fix::unsafe_edit(Edit::range_replacement("()".to_owned(), args.range())));
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        format!("Clock seeds repeat for runs in the same tick. {advice}"),
        fix,
    );
}

fn clock(checker: &Checker<'_>, func: &Expr) -> bool {
    let Some(path) = checker.semantic().resolve_qualified_name(func) else {
        return false;
    };
    match path.segments() {
        [
            "time",
            "time" | "time_ns" | "perf_counter" | "perf_counter_ns" | "monotonic" | "monotonic_ns"
            | "process_time",
        ] => resolves_to(checker, func, "time"),
        ["datetime", "datetime", "now" | "utcnow" | "today"] => {
            resolves_to(checker, func, "datetime")
        }
        _ => false,
    }
}
