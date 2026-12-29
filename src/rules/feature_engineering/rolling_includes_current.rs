use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::rules::arch::{int_value, keyword_value};
use crate::rules::pandas::method_call;
use ruff_diagnostics::{Edit, Fix};

pub static RULE: RuleMeta = RuleMeta {
    id: "feature-engineering/rolling-includes-current",
    name: "rolling-includes-current",
    pack: Pack::FeatureEngineering,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Shift the declared prior-only input before a trailing rolling reduction.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, receiver: &Expr, grouped: bool) {
    let sem = checker.semantic();
    let Some((method, _)) = sem.current_expression_grandparent().and_then(method_call) else {
        return;
    };
    if method.value.range() != call.range()
        || !matches!(
            method.attr.as_str(),
            "mean" | "sum" | "min" | "max" | "median" | "std" | "var" | "count" | "quantile"
        )
        || call.arguments.args.len() > 2
        || !call
            .arguments
            .find_argument_value("window", 0)
            .is_some_and(|w| int_value(w).is_some_and(|n| n > 0) || w.is_string_literal_expr())
        || keyword_value(call, "center")
            .is_some_and(|v| !matches!(v,Expr::BooleanLiteral(b) if !b.value))
        || keyword_value(call, "closed").is_some_and(
            |v| !matches!(v,Expr::StringLiteral(s) if matches!(s.value.to_str(),"right"|"both")),
        )
        || keyword_value(call, "axis").is_some()
    {
        return;
    }
    if let Some((_, args)) = method_call(receiver) {
        if args.find_argument_value("periods", 0).is_some_and(|p| int_value(p)==Some(0)
            || matches!(p,Expr::UnaryOp(op) if op.op==ruff_python_ast::UnaryOp::USub && int_value(&op.operand).is_some())) {
            checker.report(&RULE, call.range(), RULE.summary);
        }
        return;
    }
    // The parent of the reduction call is the next attribute in the chain.
    let shifted = matches!(
        sem.current_expressions().nth(3),
        Some(Expr::Attribute(a)) if a.attr.as_str() == "shift"
    );
    // Shifting a GroupBy returns an ungrouped series.
    let fix = (!grouped && !shifted)
        .then(|| Fix::unsafe_edit(Edit::insertion(".shift(1)".to_owned(), receiver.end())));
    checker.report_full(&RULE, RULE.severity, call.range(), RULE.summary, fix);
}
