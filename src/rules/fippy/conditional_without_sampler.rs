use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::fippy::{
    ExplainerAssignment, assigned_explainer_call, has_keyword_unpacking,
    preceding_statements_in_scope, receiver_resolves_to_range,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "fippy/conditional-without-sampler",
    name: "conditional-without-sampler",
    pack: Pack::Fippy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Require a conditional sampler for conditional fippy importance and forbid G= with distribution='marginal'.",
};

const CONDITIONAL_MESSAGE: &str = "fippy conditional importance (cfi, rfi, or distribution='conditional') raises ValueError unless a conditional sampler such as fippy.samplers.GaussianSampler(X_train) was passed to Explainer(..., sampler=...).";
const MARGINAL_G_MESSAGE: &str = "fippy conditioning set G= is only supported when distribution='conditional' and raises ValueError with distribution='marginal'. Pass distribution='conditional' with a sampler or omit G=.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, method: &str, receiver: &'a Expr) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    if method == "loo" && check_marginal_with_g(checker, call) {
        return;
    }

    let is_conditional = matches!(method, "cfi" | "rfi")
        || (matches!(method, "loo" | "shapley" | "sage") && distribution_is(call, "conditional"));
    if !is_conditional {
        return;
    }

    let Expr::Name(receiver_name) = receiver else {
        return;
    };
    let name = receiver_name.id.as_str();

    let mut lacks_sampler: Option<(bool, ruff_text_size::TextRange)> = None;
    for stmt in preceding_statements_in_scope(checker) {
        match assigned_explainer_call(checker, stmt, name) {
            ExplainerAssignment::Explainer(ctor, range) => {
                lacks_sampler = Some((explainer_lacks_sampler(ctor), range));
            }
            ExplainerAssignment::Other => lacks_sampler = None,
            ExplainerAssignment::Unchanged => {}
        }
    }

    if let Some((true, range)) = lacks_sampler
        && receiver_resolves_to_range(checker, receiver_name, range)
    {
        checker.report(&RULE, call.range(), CONDITIONAL_MESSAGE);
    }
}

fn check_marginal_with_g<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) -> bool {
    if !distribution_is(call, "marginal") {
        return false;
    }
    let Some(g_kw) = call.arguments.find_keyword("G") else {
        return false;
    };
    if matches!(g_kw.value, Expr::NoneLiteral(_)) {
        return false;
    }

    if let Some(edit) =
        remove_keyword_argument(&call.arguments, g_kw, checker.tokens(), checker.source())
    {
        checker.report_with_fix(
            &RULE,
            call.range(),
            MARGINAL_G_MESSAGE,
            Fix::unsafe_edit(edit),
        );
    } else {
        checker.report(&RULE, call.range(), MARGINAL_G_MESSAGE);
    }
    true
}

fn distribution_is(call: &ExprCall, expected: &str) -> bool {
    call.arguments.find_keyword("distribution").is_some_and(
        |kw| matches!(&kw.value, Expr::StringLiteral(s) if s.value.to_str() == expected),
    )
}

fn explainer_lacks_sampler(ctor: &ExprCall) -> bool {
    if let Some(kw) = ctor.arguments.find_keyword("sampler") {
        return matches!(kw.value, Expr::NoneLiteral(_));
    }
    !has_keyword_unpacking(&ctor.arguments)
        && !ctor.arguments.args.iter().any(Expr::is_starred_expr)
        && ctor.arguments.args.len() < 4
}
