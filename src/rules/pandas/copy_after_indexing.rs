use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{deletion, is_mask, single_index, value_range};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/copy-after-indexing",
    name: "copy-after-indexing",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Drop `.copy()` after a selection, which copy-on-write already keeps apart.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) || !call.arguments.is_empty() {
        return;
    }
    let Expr::Attribute(copy) = call.func.as_ref() else {
        return;
    };
    if !is_frame_selection(&copy.value) {
        return;
    }
    let fix = deletion(
        checker,
        TextRange::new(value_range(checker, copy).end(), call.end()),
    );
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "Copy-on-write already keeps later writes away from the original, so this copy only costs \
         memory and time. Drop .copy().",
        fix,
    );
}

/// `df.loc[...]`, `df.iloc[...]`, `df[["a", "b"]]` or `df[mask]`. A dict or a `NumPy` array also
/// takes a text label or a slice, so those two stay.
fn is_frame_selection(expr: &Expr) -> bool {
    let Expr::Subscript(subscript) = expr else {
        return false;
    };
    if let Expr::Attribute(attr) = subscript.value.as_ref()
        && matches!(attr.attr.as_str(), "loc" | "iloc")
    {
        return true;
    }
    single_index(expr).is_some_and(|(_, index)| index.is_list_expr() || is_mask(index))
}
