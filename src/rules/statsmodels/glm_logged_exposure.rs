use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::parenthesized_range;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::lists_every_argument;
use crate::rules::statsmodels::StatsmodelsCallee;

pub static RULE: RuleMeta = RuleMeta {
    id: "statsmodels/glm-logged-exposure",
    name: "glm-logged-exposure",
    pack: Pack::Statsmodels,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Statsmodels GLM logs exposure internally; pass raw exposure or use offset.",
};

pub(super) fn check(checker: &mut Checker<'_>, call: &ExprCall, callee: StatsmodelsCallee<'_>) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let (exposure_expr, exposure_kw) = if let Some(kw) = call.arguments.find_keyword("exposure") {
        (&kw.value, Some(kw))
    } else if callee == StatsmodelsCallee::Function("GLM")
        && !call.arguments.args.iter().any(Expr::is_starred_expr)
        && let Some(pos) = call.arguments.args.get(4)
    {
        (pos, None)
    } else {
        return;
    };

    let Expr::Call(log_call) = exposure_expr else {
        return;
    };
    if !is_numpy_or_math_log(checker, &log_call.func) {
        return;
    }

    let message = "Statsmodels GLM takes the natural log of exposure. Pass positive exposure on its original scale or use offset for values already on the log scale.";

    let is_simple_log = log_call.arguments.args.len() == 1
        && !log_call.arguments.args[0].is_starred_expr()
        && log_call.arguments.keywords.is_empty();

    let evidence = Evidence::note(
        log_call.func.range(),
        "Exposure is passed through a logarithm",
    );
    if is_simple_log {
        let inner = &log_call.arguments.args[0];
        let fix = (!checker
            .indexer()
            .comment_ranges()
            .intersects(log_call.range()))
        .then(|| {
            let replacement = if let Some(paren_range) =
                parenthesized_range(inner.into(), (&log_call.arguments).into(), checker.tokens())
            {
                checker.slice(paren_range).to_string()
            } else if matches!(inner, Expr::Named(_) | Expr::Yield(_) | Expr::YieldFrom(_))
                || matches!(inner, Expr::Generator(gen_expr) if !gen_expr.parenthesized)
            {
                format!("({})", checker.slice(inner))
            } else {
                checker.slice(inner).to_string()
            };
            Fix::unsafe_edit(Edit::range_replacement(replacement, log_call.range()))
        });
        checker.report_fact(&RULE, log_call.range(), message, fix, evidence);
        return;
    }

    let positional_offset = match callee {
        StatsmodelsCallee::Function("GLM") => call.arguments.args.len() >= 4,
        StatsmodelsCallee::Function("glm") | StatsmodelsCallee::FromFormula("GLM") => {
            call.arguments.args.len() >= 6
        }
        _ => false,
    };
    let fix = if let Some(kw) = exposure_kw
        && let Some(arg_id) = &kw.arg
        && !positional_offset
        && lists_every_argument(&call.arguments)
        && call.arguments.find_keyword("offset").is_none()
    {
        Some(Fix::unsafe_edit(Edit::range_replacement(
            "offset".to_string(),
            arg_id.range(),
        )))
    } else {
        None
    };
    checker.report_fact(&RULE, call.range(), message, fix, evidence);
}

fn is_numpy_or_math_log(checker: &Checker<'_>, func: &Expr) -> bool {
    let is_numpy = checker.resolves_unambiguously_to_module(func, "numpy");
    let is_math = !is_numpy && checker.resolves_unambiguously_to_module(func, "math");
    if !is_numpy && !is_math {
        return false;
    }
    let expected_root = if is_numpy { "numpy" } else { "math" };
    checker
        .semantic()
        .resolve_qualified_name(func)
        .is_some_and(|q| q.segments() == [expected_root, "log"])
}
