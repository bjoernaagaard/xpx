use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    add_argument, last_argument_range, lists_every_argument, method_suffix_range, receiver_source,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/set-index-then-resample",
    name: "set-index-then-resample",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass the time column to `resample` with `on=` instead of making it the index.",
};

/// Check `df.set_index("time").resample("D")["load"].sum()`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(resample) = call.func.as_ref() else {
        return;
    };
    let Expr::Call(indexed) = resample.value.as_ref() else {
        return;
    };
    let (Expr::Attribute(set_index), [column @ (Expr::StringLiteral(_) | Expr::FString(_))], []) = (
        indexed.func.as_ref(),
        indexed.arguments.args.as_ref(),
        indexed.arguments.keywords.as_ref(),
    ) else {
        return;
    };
    let arguments = &call.arguments;
    if set_index.attr.as_str() != "set_index"
        || ["on", "level"]
            .iter()
            .any(|name| arguments.find_keyword(name).is_some())
        || !is_aggregated(checker)
    {
        return;
    }
    let Some(last) = last_argument_range(checker, arguments) else {
        return;
    };
    let column = checker.slice(column);
    let message = format!(
        "resample takes on=, so the column does not have to become the index first. Write \
         {}.resample({}, on={column}).",
        receiver_source(checker, indexed),
        checker.slice(TextRange::new(arguments.inner_range().start(), last.end()))
    );
    let fix = method_suffix_range(checker, indexed)
        .filter(|_| lists_every_argument(arguments))
        .and_then(|suffix| add_argument(checker, call, &format!("on={column}"), suffix));
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

/// Returns `true` if a named aggregation follows the current expression, also after a selection of
/// columns. `asfreq` raises with `on=`, and a function given to `agg` sees other data.
fn is_aggregated(checker: &Checker<'_>) -> bool {
    let mut around = checker.semantic().current_expressions();
    let Some(call) = around.next() else {
        return false;
    };
    let mut parent = around.next();
    if let Some(Expr::Subscript(selection)) = parent {
        if selection.value.range() != call.range() {
            return false;
        }
        parent = around.next();
    }
    matches!(
        parent,
        Some(Expr::Attribute(attr)) if matches!(
            attr.attr.as_str(),
            "sum"
                | "mean"
                | "min"
                | "max"
                | "median"
                | "std"
                | "var"
                | "sem"
                | "count"
                | "size"
                | "first"
                | "last"
                | "ohlc"
                | "nunique"
                | "prod"
        )
    )
}
