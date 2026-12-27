use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/apply-pd-series",
    name: "apply-pd-series",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace `s.apply(pd.Series)` with `pd.DataFrame(s.tolist(), index=s.index)`.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return;
    };
    if attr.attr.as_str() != "apply" {
        return;
    }
    if !call.arguments.keywords.is_empty() || call.arguments.args.len() != 1 {
        return;
    }
    if !is_string_subscript(&attr.value) {
        return;
    }

    let arg = &call.arguments.args[0];
    let Some(series_expr) = match_pd_series_callback(checker, arg) else {
        return;
    };

    let series_src = checker.slice(attr.value.as_ref());
    if let Expr::Attribute(series_attr) = series_expr
        && is_repeatable_receiver(&attr.value)
    {
        let pd_prefix = checker.slice(series_attr.value.as_ref());
        let replacement =
            format!("{pd_prefix}.DataFrame({series_src}.tolist(), index={series_src}.index)");
        let message = format!(
            "apply(pd.Series) builds one Series per row. Build the frame once with {replacement}."
        );
        let fix = Fix::unsafe_edit(Edit::range_replacement(replacement, call.range()));
        checker.report_with_fix(&RULE, call.range(), message, fix);
    } else {
        let message = format!(
            "apply(pd.Series) builds one Series per row. Build the frame once with DataFrame({series_src}.tolist(), index={series_src}.index)."
        );
        checker.report(&RULE, call.range(), message);
    }
}

fn is_string_subscript(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Subscript(sub) if matches!(sub.slice.as_ref(), Expr::StringLiteral(_))
    )
}

/// Returns `true` if evaluating `expr` twice is free of call/mutation side effects (e.g.
/// `df["pair"]`, `self.df["pair"]`, not `next(frames)["pair"]`).
fn is_repeatable_receiver(expr: &Expr) -> bool {
    match expr {
        Expr::Name(_)
        | Expr::StringLiteral(_)
        | Expr::NumberLiteral(_)
        | Expr::BooleanLiteral(_)
        | Expr::NoneLiteral(_) => true,
        Expr::Attribute(attr) => is_repeatable_receiver(&attr.value),
        Expr::Subscript(sub) => {
            is_repeatable_receiver(&sub.value) && is_repeatable_receiver(&sub.slice)
        }
        _ => false,
    }
}

/// If `arg` is `pd.Series` or `lambda x: pd.Series(x)`, return the `pd.Series` expression.
fn match_pd_series_callback<'a>(checker: &Checker<'a>, arg: &'a Expr) -> Option<&'a Expr> {
    if is_pandas_series(checker, arg) {
        return Some(arg);
    }

    let Expr::Lambda(lambda) = arg else {
        return None;
    };
    let params = lambda.parameters.as_deref()?;
    if params.args.len() != 1
        || !params.posonlyargs.is_empty()
        || !params.kwonlyargs.is_empty()
        || params.vararg.is_some()
        || params.kwarg.is_some()
    {
        return None;
    }
    let param_name = params.args[0].parameter.name.as_str();
    let Expr::Call(inner) = lambda.body.as_ref() else {
        return None;
    };
    if !inner.arguments.keywords.is_empty() || inner.arguments.args.len() != 1 {
        return None;
    }
    if !matches!(&inner.arguments.args[0], Expr::Name(n) if n.id.as_str() == param_name) {
        return None;
    }
    if expr_head_name(&inner.func) == Some(param_name) {
        return None;
    }
    is_pandas_series(checker, &inner.func).then_some(inner.func.as_ref())
}

fn is_pandas_series(checker: &Checker<'_>, expr: &Expr) -> bool {
    checker.resolves_unambiguously_to_module(expr, "pandas")
        && checker
            .semantic()
            .matches_qualified_name(expr, &["pandas", "Series"])
}

fn expr_head_name(mut expr: &Expr) -> Option<&str> {
    while let Expr::Attribute(attr) = expr {
        expr = &attr.value;
    }
    match expr {
        Expr::Name(name) => Some(name.id.as_str()),
        _ => None,
    }
}
