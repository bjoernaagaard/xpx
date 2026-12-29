use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::set_keyword;
use crate::rules::pandas::{enclosing_suite, is_name, lists_every_argument, method_call};
use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall, Stmt, helpers::is_const_false};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "statsforecast/fitted-values-without-fitted",
    name: "fitted-values-without-fitted",
    pack: Pack::Statsforecast,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass fitted=True to StatsForecast.forecast before calling forecast_fitted_values().",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &ExprCall, receiver: &'a Expr) {
    let Expr::Name(model) = receiver else { return };
    let Some(previous) = super::previous_statement(checker) else {
        return;
    };
    let forecast = match previous {
        Stmt::Expr(stmt) => &stmt.value,
        Stmt::Assign(stmt) if matches!(stmt.targets.as_slice(), [Expr::Name(target)] if target.id != model.id) => {
            &stmt.value
        }
        _ => return,
    };
    let Some((method, args)) = method_call(forecast) else {
        return;
    };
    if method.attr.as_str() != "forecast"
        || !is_name(&method.value, &model.id)
        || !lists_every_argument(args)
        || args.args.len() > 2
        || args
            .find_keyword("fitted")
            .is_some_and(|kw| !is_const_false(&kw.value))
    {
        return;
    }
    let Some(id) = checker.semantic().current_statement_id() else {
        return;
    };
    let Some(Stmt::Assign(init)) =
        enclosing_suite(checker, previous, id).and_then(|suite| suite.previous_sibling())
    else {
        return;
    };
    if !checker.all_assignments_match(receiver, |rhs| {
        rhs.range() == init.value.range() && is_statsforecast(checker, rhs)
    }) {
        return;
    }
    let fix = set_keyword(checker, args, "fitted", "True").map(Fix::unsafe_edit);
    checker.report_fact(
        &RULE,
        call.range(),
        RULE.summary,
        fix,
        Evidence::note(
            forecast.range(),
            "Preceding forecast does not request fitted values",
        ),
    );
}

fn is_statsforecast(checker: &Checker<'_>, rhs: &Expr) -> bool {
    let Expr::Call(ctor) = rhs else { return false };
    checker.resolves_unambiguously_to_module(&ctor.func, "statsforecast")
        && !crate::rules::cvxpy::ambiguous_class_binding(checker, &ctor.func)
        && checker
            .semantic()
            .resolve_qualified_name(&ctor.func)
            .is_some_and(|q| {
                matches!(
                    q.segments(),
                    ["statsforecast", "StatsForecast"] | ["statsforecast", "core", "StatsForecast"]
                )
            })
}
