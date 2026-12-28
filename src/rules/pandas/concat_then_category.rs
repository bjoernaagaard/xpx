use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{add_argument, is_pandas_function, value_range};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/concat-then-category",
    name: "concat-then-category",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Join categorical parts with `union_categories=True` instead of a second cast.",
};

/// Check a call to `astype`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(astype) = call.func.as_ref() else {
        return;
    };
    let ([Expr::StringLiteral(dtype)], []) = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return;
    };
    let Expr::Call(concat) = astype.value.as_ref() else {
        return;
    };
    if dtype.value.to_str() != "category"
        || !is_pandas_function(checker, &concat.func, "concat")
        || concat.arguments.find_keyword("union_categories").is_some()
    {
        return;
    }
    let cast = TextRange::new(value_range(checker, astype).end(), call.end());
    let fix = add_argument(checker, concat, "union_categories=True", cast);
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "concat(..., union_categories=True) keeps the categorical dtype without a second pass over \
         the data. This needs pandas 3.1 or later.",
        fix,
    );
}
