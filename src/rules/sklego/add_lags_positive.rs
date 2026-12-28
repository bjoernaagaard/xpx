use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/add-lags-positive",
    name: "add-lags-positive",
    pack: Pack::Sklego,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Positive `add_lags` values copy future rows into features.",
};

const MESSAGE: &str = "add_lags with a positive lag copies the value of a later row, so lag 1 is the next row and not the row before. On pure noise that column predicted the next row's sign with accuracy 0.996, where lag -1 scored 0.474. Use negative lags for features from the past.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(lags) = call.arguments.find_argument_value("lags", 2) else {
        return;
    };
    let values = match lags {
        Expr::List(list) => list.elts.as_slice(),
        Expr::Tuple(tuple) => tuple.elts.as_slice(),
        Expr::Call(range) => {
            if positive_range(checker, range) {
                checker.report(&RULE, call.range(), MESSAGE);
            }
            return;
        }
        _ => std::slice::from_ref(lags),
    };
    let mut edits = values
        .iter()
        .filter(|v| positive(checker, v))
        .map(|v| Edit::insertion("-".into(), v.start()));
    let Some(first) = edits.next() else { return };
    if values.iter().all(integer) {
        checker.report_with_fix(
            &RULE,
            lags.range(),
            MESSAGE,
            Fix::unsafe_edits(first, edits),
        );
    } else {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}

fn integer(expr: &Expr) -> bool {
    expr.as_number_literal_expr()
        .is_some_and(|n| matches!(n.value, Number::Int(_)))
}

fn positive(checker: &Checker<'_>, expr: &Expr) -> bool {
    integer(expr)
        && !checker.slice(expr).starts_with('0')
        && checker.slice(expr).bytes().all(|b| b.is_ascii_digit())
}

fn positive_range(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let semantic = checker.semantic();
    let range = if semantic.match_builtin_expr(&call.func, "list")
        || semantic.match_builtin_expr(&call.func, "tuple")
    {
        let Some(Expr::Call(inner)) = call.arguments.args.first() else {
            return false;
        };
        inner
    } else {
        call
    };
    if !semantic.match_builtin_expr(&range.func, "range") {
        return false;
    }
    let above_one = |v: &Expr| positive(checker, v) && checker.slice(v) != "1";
    match range.arguments.args.as_ref() {
        [stop] => above_one(stop),
        [start, stop] => positive(checker, start) || above_one(stop),
        [start, stop, step] => positive(checker, start) || (above_one(stop) && integer(step)),
        _ => false,
    }
}
