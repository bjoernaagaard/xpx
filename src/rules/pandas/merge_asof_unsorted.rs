use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::any_over_body;
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{is_pandas_function, is_repeatable, range_in_parent, source_as_receiver};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/merge-asof-unsorted",
    name: "merge-asof-unsorted",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Sort both frames by the key before `merge_asof`, which raises on unsorted keys.",
};

/// Check a call to `pd.merge_asof`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE)
        || !is_pandas_function(checker, &call.func, "merge_asof")
        || sorts_nearby(checker)
    {
        return;
    }
    let (message, fix) = sorted_call(checker, call).unwrap_or_else(|| {
        let message = "merge_asof raises ValueError \"left keys must be sorted\" unless both \
                       frames are sorted by the key, and nothing here sorts them. Sort each side \
                       first, as in pd.merge_asof(left.sort_values(\"t\"), \
                       right.sort_values(\"t\"), on=\"t\").";
        (message.to_string(), None)
    });
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

/// Returns `true` if the function around the call, or the module, sorts anything.
fn sorts_nearby(checker: &Checker<'_>) -> bool {
    let body = checker
        .semantic()
        .current_statements()
        .find_map(Stmt::as_function_def_stmt)
        .map_or(checker.module_body(), |function| &function.body);
    any_over_body(body, |expr| {
        matches!(
            expr,
            Expr::Attribute(attr) if matches!(attr.attr.as_str(), "sort_values" | "sort_index")
        )
    })
}

/// `pd.merge_asof(left.sort_values("t"), right.sort_values("t"), on="t")` for two frames given by
/// position and a key given by `on=`.
fn sorted_call(checker: &Checker<'_>, call: &ExprCall) -> Option<(String, Option<Fix>)> {
    let arguments = &call.arguments;
    let [left, right, ..] = arguments.args.as_ref() else {
        return None;
    };
    if left.is_starred_expr() || right.is_starred_expr() {
        return None;
    }
    let key = &arguments.find_keyword("on")?.value;
    let sorted = |frame: &Expr| {
        format!(
            "{}.sort_values({})",
            source_as_receiver(checker, frame, arguments.into()),
            checker.slice(key)
        )
    };
    let (sorted_left, sorted_right) = (sorted(left), sorted(right));
    let left = range_in_parent(checker, left, arguments.into());
    let right = range_in_parent(checker, right, arguments.into());
    let rest = checker
        .slice(TextRange::new(right.end(), arguments.inner_range().end()))
        .trim_end();
    let message = format!(
        "merge_asof raises ValueError \"left keys must be sorted\" unless both frames are sorted \
         by the key, and nothing here sorts them. Write {}({sorted_left}, {sorted_right}{rest}).",
        checker.slice(call.func.as_ref())
    );
    let fix = is_repeatable(key).then(|| {
        Fix::unsafe_edits(
            Edit::range_replacement(sorted_left, left),
            [Edit::range_replacement(sorted_right, right)],
        )
    });
    Some((message, fix))
}
