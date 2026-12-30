use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Expr, ExprCall, ExprIf};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::{ImportEdit, has_valid_import_binding};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, ValueCallback, ValueLambda, can_write_receiver, is_elementwise, is_value_comparison,
    isolated_module_member, receiver_source, report_rewrite, substitute,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/apply-condition",
    name: "apply-condition",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use `np.where` or `clip` on the whole column instead of a condition per value.",
};

const MESSAGE: &str = "A condition per value runs in Python. Use np.where(condition, a, b) on the \
                       whole column, or clip for min and max.";

pub(super) fn check<'a>(checker: &mut Checker<'a>, site: &ValueCallback<'a>) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(lambda) = site.lambda else {
        return;
    };
    let rewrite = match lambda.body {
        Expr::If(condition) if !reduces_a_series(lambda.body) => {
            rewrite_condition(checker, site, lambda, condition)
        }
        Expr::Call(call) => {
            let Some(bound) = ["min", "max"]
                .into_iter()
                .find(|name| checker.semantic().match_builtin_expr(&call.func, name))
            else {
                return;
            };
            match limit_of(call, lambda) {
                Some(limit) if lambda.mentions_parameter(limit) => return,
                Some(limit) => {
                    let side = if bound == "min" { "upper" } else { "lower" };
                    (!site.is_index()).then(|| {
                        Rewrite::from(format!(
                            "{}.clip({side}={})",
                            receiver_source(checker, site.call),
                            checker.slice(limit)
                        ))
                    })
                }
                None if site.is_map || reduces_a_series(lambda.body) => return,
                None => None,
            }
        }
        _ => return,
    };
    report_rewrite(checker, &RULE, site.call, MESSAGE.to_string(), rewrite);
}

/// The other argument of `min(v, limit)` or `min(limit, v)`.
fn limit_of<'a>(call: &'a ExprCall, lambda: ValueLambda<'a>) -> Option<&'a Expr> {
    let ([first, second], []) = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return None;
    };
    let limit = if lambda.is_parameter(first) {
        second
    } else if lambda.is_parameter(second) {
        first
    } else {
        return None;
    };
    (!limit.is_starred_expr()).then_some(limit)
}

/// Returns `true` if `expr` reduces a Series, as in `x.isnull().all()`. Such a lambda gets a whole
/// Series per group and not one value.
fn reduces_a_series(expr: &Expr) -> bool {
    any_over_expr(expr, |inner| {
        matches!(
            inner,
            Expr::Call(call) if matches!(
                call.func.as_ref(),
                Expr::Attribute(attr) if matches!(
                    attr.attr.as_str(),
                    "all" | "any" | "sum" | "mean" | "fillna" | "nunique"
                )
            )
        )
    })
}

/// `lambda v: a if v > 50 else b` -> `pd.Series(np.where(column > 50, a, b), index=column.index)`.
///
/// Only a comparison that works on a whole column gets the fix, and only when `NumPy` is imported.
fn rewrite_condition<'a>(
    checker: &Checker<'a>,
    site: &ValueCallback<'a>,
    lambda: ValueLambda<'a>,
    condition: &'a ExprIf,
) -> Option<Rewrite> {
    let Expr::Compare(test) = condition.test.as_ref() else {
        return None;
    };
    if !test.ops.iter().all(|op| is_value_comparison(*op))
        || !lambda.mentions_parameter(&condition.test)
        || lambda.mentions_parameter(&condition.body)
        || lambda.mentions_parameter(&condition.orelse)
        || site.is_index()
        || !is_elementwise(checker, &condition.test, lambda, &|expr| {
            lambda.is_parameter(expr)
        })
    {
        return None;
    }
    let np_where = checker
        .semantic()
        .resolve_qualified_import_name("numpy", "where")?
        .into_name();
    let (head, expected): (_, &[&str]) = match np_where.strip_suffix(".where") {
        Some(head) => (head, &["numpy"]),
        None => (np_where.as_str(), &["numpy", "where"]),
    };
    if !has_valid_import_binding(checker, head, expected, site.call.start()) {
        return None;
    }
    let (series, import) = isolated_module_member(checker, "pandas", "pd", "Series")?;
    let import = import.combine(ImportEdit::reuse(checker, head));
    let column = receiver_source(checker, site.call);
    let (test, uses) = substitute(checker, &condition.test, |expr| {
        lambda.is_parameter(expr).then(|| column.to_string())
    });
    can_write_receiver(site.receiver, uses + 1).then(|| Rewrite {
        text: format!(
            "{series}({np_where}({test}, {}, {}), index={column}.index)",
            checker.slice(condition.body.as_ref()),
            checker.slice(condition.orelse.as_ref())
        ),
        import,
    })
}
