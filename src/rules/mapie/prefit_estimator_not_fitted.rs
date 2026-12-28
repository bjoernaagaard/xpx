use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{expected_to_raise, has_unpacking, keyword, leaf, member};
use crate::rules::arch::append_keyword;
use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "mapie/prefit-estimator-not-fitted",
    name: "prefit-estimator-not-fitted",
    pack: Pack::Mapie,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Fit the estimator before using prefit mode.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if let Expr::Attribute(attr) = &*call.func
        && attr.attr.as_str() == "fit"
    {
        let prefit = |expr: &'a Expr| {
            expr.as_call_expr()
                .is_some_and(|c| split(checker, c) == Some(false))
        };
        let receiver = &*attr.value;
        if (prefit(receiver) || checker.all_assignments_match(receiver, prefit))
            && !expected_to_raise(checker)
        {
            let fix = receiver
                .as_call_expr()
                .and_then(|c| disable_prefit(checker, c));
            checker.report_full(&RULE,RULE.severity,call.range(),
       "Calling fit with prefit=True raises ValueError. Pass prefit=False or use an already fitted estimator and call conformalize.",fix);
        }
    } else if split(checker, call) == Some(true) && !expected_to_raise(checker) {
        checker.report(&RULE,call.range(),
      "This new estimator is unfitted, but prefit defaults to True. Pass prefit=False and call fit before conformalize, or supply a fitted estimator.");
    } else if member(checker, &call.func) == Some("ConformalizedQuantileRegressor")
        && keyword(call, "prefit").is_some_and(is_true)
        && call
            .arguments
            .find_argument_value("estimator", 0)
            .is_some_and(single_estimator)
        && !expected_to_raise(checker)
    {
        checker.report(&RULE,call.range(),
     "A prefit quantile regressor needs three fitted estimators for the lower quantile, upper quantile and median.");
    }
}

fn is_true(expr: &Expr) -> bool {
    expr.as_boolean_literal_expr().is_some_and(|b| b.value)
}

// For prefit split wrappers, distinguish new estimators (reported at construction)
// from existing ones (reported only when fit is called).
fn split<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> Option<bool> {
    let estimator = match member(checker, &call.func)? {
        "ConditionalSplitConformalRegressor" | "ConditionalSplitConformalClassifier" => {
            keyword(call, "estimator")
        }
        "SplitConformalRegressor" | "SplitConformalClassifier" => {
            call.arguments.find_argument_value("estimator", 0)
        }
        _ => return None,
    };
    if has_unpacking(call) || keyword(call, "prefit").is_some_and(|e| !is_true(e)) {
        return None;
    }
    Some(estimator.is_some_and(fresh))
}

fn class(expr: &Expr) -> bool {
    leaf(expr).is_some_and(|s| {
        s == "make_pipeline" || s.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
    })
}

fn fresh(expr: &Expr) -> bool {
    let Some(c) = expr.as_call_expr() else {
        return false;
    };
    class(&c.func)
        && leaf(&c.func) != Some("FrozenEstimator")
        && !c.arguments.args.iter().any(|a| {
            a.as_call_expr().is_some_and(|nested| {
                nested
                    .func
                    .as_attribute_expr()
                    .is_some_and(|attr| attr.attr.as_str() == "fit")
            })
        })
}

fn single_estimator(expr: &Expr) -> bool {
    let Some(c) = expr.as_call_expr() else {
        return false;
    };
    class(&c.func)
        || matches!(&*c.func,Expr::Attribute(a) if a.attr.as_str()=="fit" && a.value.as_call_expr().is_some_and(|base| class(&base.func)))
}

fn disable_prefit(checker: &Checker<'_>, call: &ExprCall) -> Option<Fix> {
    if keyword(call, "prefit").is_some()
        || call.arguments.args.len() >= 4
        || call.arguments.args.iter().any(Expr::is_starred_expr)
        || has_trivia(checker, call)
    {
        return None;
    }
    append_keyword(checker, &call.arguments, "prefit=False").map(Fix::unsafe_edit)
}

fn has_trivia(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let args = &call.arguments;
    checker.indexer().comment_ranges().intersects(args.range())
        || checker
            .indexer()
            .continuation_line_starts()
            .iter()
            .any(|&start| {
                start < args.end()
                    && checker.locator().line_index(start)
                        >= checker.locator().line_index(args.start())
            })
}
