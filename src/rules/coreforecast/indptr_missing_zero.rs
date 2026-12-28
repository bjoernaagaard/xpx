use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::has_continuation_on_range_lines;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::coreforecast::has_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "coreforecast/indptr-missing-zero",
    name: "indptr-missing-zero",
    pack: Pack::Coreforecast,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "GroupedArray offsets must start at zero.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if !checker.is_rule_enabled(&RULE) || has_unpacking(&call.arguments) {
        return;
    }

    let Some(Expr::Call(array_call)) = call.arguments.find_argument_value("indptr", 1) else {
        return;
    };
    if !is_numpy_array_call(checker, array_call) {
        return;
    }

    let Some(first_arg) = array_call.arguments.args.first() else {
        return;
    };
    let (seq_range, elts) = match first_arg {
        Expr::List(list) => (list.range(), list.elts.as_slice()),
        Expr::Tuple(tuple) if tuple.parenthesized => (tuple.range(), tuple.elts.as_slice()),
        _ => return,
    };

    let Some(first_elt) = elts.first() else {
        return;
    };
    if !is_positive_int_literal(first_elt) {
        return;
    }
    if checker.indexer().comment_ranges().intersects(seq_range)
        || has_continuation_on_range_lines(checker, seq_range)
    {
        return;
    }

    let fix = Fix::unsafe_edit(Edit::insertion("0, ".to_string(), first_elt.start()));
    checker.report_with_fix(
        &RULE,
        seq_range,
        "GroupedArray offsets must start at zero. A first offset above zero leaves those observations outside any series. Prepend 0 if these offsets are cumulative series lengths.",
        fix,
    );
}

fn is_numpy_array_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    if !checker.resolves_unambiguously_to_module(&call.func, "numpy") {
        return false;
    }
    checker
        .semantic()
        .resolve_qualified_name(&call.func)
        .is_some_and(|q| q.segments() == ["numpy", "array"])
}

fn is_positive_int_literal(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::NumberLiteral(num)
            if matches!(&num.value, Number::Int(v) if v.as_i64() != Some(0))
    )
}
