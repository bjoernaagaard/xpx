use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{is_grouped_by_key, method_call, receiver_source, replacement};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/groupby-first-skips-missing",
    name: "groupby-first-skips-missing",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass `skipna=False` to `first` and `last` to get one whole row of each group.",
};

/// Check a call to `first` or `last`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return;
    };
    if !call.arguments.is_empty()
        || !is_grouped_by_key(&attr.value)
        || selects_one_column(&attr.value)
        || any_over_expr(&attr.value, is_series_call)
    {
        return;
    }
    let method = attr.attr.as_str();
    let message = format!(
        "{method}() takes the first value that is not missing in each column, so one result row \
         can mix rows. Write {}.{method}(skipna=False) for the whole first row.",
        receiver_source(checker, call)
    );
    let fix = replacement(
        checker,
        call.arguments.range(),
        "(skipna=False)".to_string(),
    );
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

/// Returns `true` for `grouped["b"]`, `grouped.b` and `grouped[["b"]]`, also before `resample`.
/// One column cannot mix rows.
fn selects_one_column(grouped: &Expr) -> bool {
    match grouped {
        Expr::Attribute(_) => true,
        Expr::Subscript(subscript) => match subscript.slice.as_ref() {
            Expr::StringLiteral(_) | Expr::FString(_) => true,
            Expr::List(list) => {
                matches!(list.elts.as_slice(), [column] if !column.is_starred_expr())
            }
            _ => false,
        },
        Expr::Call(_) => method_call(grouped).is_some_and(|(attr, _)| {
            attr.attr.as_str() == "resample" && selects_one_column(&attr.value)
        }),
        _ => false,
    }
}

/// Returns `true` for `pd.Series(...)`.
fn is_series_call(expr: &Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    match call.func.as_ref() {
        Expr::Name(name) => name.id.as_str() == "Series",
        Expr::Attribute(attr) => attr.attr.as_str() == "Series",
        _ => false,
    }
}
