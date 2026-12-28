use ruff_python_ast::{Expr, ExprSlice, ExprSubscript, Int, Number, UnaryOp};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    add_argument, has_comment, has_trailing_comma, is_pandas_function, lists_every_argument,
    range_in_parent,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/date-range-slice",
    name: "date-range-slice",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Leave out the end of a `date_range` with `inclusive=\"left\"` instead of `[:-1]`.",
};

pub fn check<'a>(checker: &mut Checker<'a>, subscript: &'a ExprSubscript) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let (Expr::Call(call), Expr::Slice(slice)) =
        (subscript.value.as_ref(), subscript.slice.as_ref())
    else {
        return;
    };
    let arguments = &call.arguments;
    let has_keyword = |name: &str| arguments.find_keyword(name).is_some();
    if !is_all_but_last(slice)
        || !is_pandas_function(checker, &call.func, "date_range")
        // With a number of steps the range has no end point to leave out.
        || arguments.find_argument("periods", 2).is_some()
        || has_keyword("inclusive")
        || has_trailing_comma(checker, arguments)
        || has_comment(checker, subscript.range())
    {
        return;
    }
    let argument = "inclusive=\"left\"";
    let range = range_in_parent(checker, &subscript.value, subscript.into());
    // The old name of `inclusive` is `closed`, and pandas refuses both in one call.
    let fix = (lists_every_argument(arguments) && !has_keyword("closed"))
        .then(|| {
            let slice = TextRange::new(range.end(), subscript.end());
            add_argument(checker, call, argument, slice)
        })
        .flatten();
    let message = format!(
        "date_range takes {argument}, which leaves out the end point. Write {}({}, {argument}).",
        checker.slice(call.func.as_ref()),
        checker.slice(arguments.inner_range())
    );
    checker.report_full(&RULE, RULE.severity, subscript.range(), message, fix);
}

/// Returns `true` for `:-1`.
fn is_all_but_last(slice: &ExprSlice) -> bool {
    let (None, Some(Expr::UnaryOp(upper)), None) =
        (&slice.lower, slice.upper.as_deref(), &slice.step)
    else {
        return false;
    };
    upper.op == UnaryOp::USub
        && matches!(
            upper.operand.as_ref(),
            Expr::NumberLiteral(number) if matches!(&number.value, Number::Int(last) if *last == Int::ONE)
        )
}
