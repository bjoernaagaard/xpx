use ruff_python_ast::{Expr, ExprCall};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{Rewrite, receiver_source, report_rewrite};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/filter-items",
    name: "filter-items",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Select columns with `df[names]`, which raises on a missing name.",
};

/// Check a call to `filter`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let ([], [items]) = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return;
    };
    if items.arg.as_deref() != Some("items") {
        return;
    }
    let is_boolean_list = |expr: &Expr| {
        matches!(expr, Expr::List(list) if !list.elts.is_empty()
            && list.elts.iter().all(|elt| matches!(elt, Expr::BooleanLiteral(_))))
    };
    if is_boolean_list(&items.value) || checker.all_assignments_match(&items.value, is_boolean_list)
    {
        return;
    }
    let text = format!(
        "{}[{}]",
        receiver_source(checker, call),
        checker.slice(&items.value)
    );
    let message = format!(
        "filter(items=) skips a name that is missing without an error, and pandas 3.1 says it will \
         be deprecated. Write {text}, which raises on a missing name."
    );
    // `df["a", "b"]` is one label, and pandas refuses a set or a dict.
    let is_other_key = |expr: &Expr| {
        matches!(
            expr,
            Expr::Tuple(_)
                | Expr::Set(_)
                | Expr::SetComp(_)
                | Expr::Dict(_)
                | Expr::DictComp(_)
                | Expr::Generator(_)
        )
    };
    let can_index =
        !is_other_key(&items.value) && !checker.all_assignments_match(&items.value, is_other_key);
    let rewrite = can_index.then(|| Rewrite::from(text));
    report_rewrite(checker, &RULE, call, message, rewrite);
}
