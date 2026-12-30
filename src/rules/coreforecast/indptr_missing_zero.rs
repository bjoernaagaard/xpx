use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::parenthesized_range;
use ruff_python_ast::{Expr, ExprCall, Number};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::edits::has_continuation_on_range_lines;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::lists_every_argument;

pub static RULE: RuleMeta = RuleMeta {
    id: "coreforecast/indptr-missing-zero",
    name: "indptr-missing-zero",
    pack: Pack::Coreforecast,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "GroupedArray offsets must start at zero.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if !checker.is_rule_enabled(&RULE) || !lists_every_argument(&call.arguments) {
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
    if !is_positive_decimal_int_literal(checker, first_elt) {
        return;
    }
    if checker.indexer().comment_ranges().intersects(seq_range)
        || has_continuation_on_range_lines(checker, seq_range)
    {
        return;
    }

    let insert_at = parenthesized_range(first_elt.into(), first_arg.into(), checker.tokens())
        .map_or(first_elt.start(), ruff_text_size::TextRange::start);
    let fix = Fix::unsafe_edit(Edit::insertion("0, ".to_string(), insert_at));
    let message = "GroupedArray offsets must start at zero. A first offset above zero leaves those observations outside any series. Prepend 0 if these offsets are cumulative series lengths.";
    checker.report_fact(
        &RULE,
        seq_range,
        message,
        Some(fix),
        Evidence::note(first_elt.range(), "First offset is a positive integer"),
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

fn is_positive_decimal_int_literal(checker: &Checker<'_>, expr: &Expr) -> bool {
    if !matches!(
        expr,
        Expr::NumberLiteral(num) if matches!(&num.value, Number::Int(_))
    ) {
        return false;
    }
    let raw = checker.slice(expr);
    raw.as_bytes()
        .first()
        .is_some_and(|b| matches!(b, b'1'..=b'9'))
        && raw.bytes().all(|b| b.is_ascii_digit() || b == b'_')
}
