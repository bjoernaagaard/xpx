use ruff_python_ast::helpers::is_const_true;
use ruff_python_ast::{Arguments, Expr, ExprCall};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{Rewrite, is_pandas_function, receiver_source, report_rewrite, source_as_receiver};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/merge-on-both-indexes",
    name: "merge-on-both-indexes",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Write a merge on both indexes as `join`, which pairs rows by index label.",
};

/// Check `left.merge(right, left_index=True, right_index=True)` and the `pd.merge` form.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE)
        || !is_true(&call.arguments, "left_index")
        || !is_true(&call.arguments, "right_index")
    {
        return;
    }
    let is_joinable = call.arguments.keywords.iter().all(|keyword| {
        matches!(
            keyword.arg.as_deref(),
            Some("left_index" | "right_index" | "how" | "validate" | "sort")
        )
    });
    let (left, others) = if is_pandas_function(checker, &call.func, "merge") {
        // The rule leaves `pd.merge` with another option, such as `suffixes`, alone.
        let ([left, others @ ..], true) = (call.arguments.args.as_ref(), is_joinable) else {
            return;
        };
        if left.is_starred_expr() || others.is_empty() {
            return;
        }
        let left = source_as_receiver(checker, left, (&call.arguments).into());
        (left, others)
    } else {
        (
            receiver_source(checker, call).to_string(),
            call.arguments.args.as_ref(),
        )
    };
    let rewrite = match others {
        [right] if is_joinable && !right.is_starred_expr() => Some(Rewrite::from(joined(
            checker,
            &left,
            right,
            &call.arguments,
        ))),
        _ => None,
    };
    let message = format!(
        "A merge on both indexes is a join. Write {left}.join(..., how=...), which says that the \
         rows are paired by index label. merge keeps the shared labels unless how= says otherwise, \
         which is how=\"inner\" in join."
    );
    report_rewrite(checker, &RULE, call, message, rewrite);
}

fn is_true(arguments: &Arguments, keyword: &str) -> bool {
    arguments
        .find_keyword(keyword)
        .is_some_and(|flag| is_const_true(&flag.value))
}

/// `left.join(right, how="inner")`.
fn joined(checker: &Checker<'_>, left: &str, right: &Expr, arguments: &Arguments) -> String {
    let mut options: Vec<&str> = arguments
        .keywords
        .iter()
        .filter(|keyword| !matches!(keyword.arg.as_deref(), Some("left_index" | "right_index")))
        .map(|keyword| checker.slice(keyword))
        .collect();
    if arguments.find_keyword("how").is_none() {
        options.push("how=\"inner\"");
    }
    format!(
        "{left}.join({}, {})",
        checker.slice(super::range_in_parent(checker, right, arguments.into())),
        options.join(", ")
    )
}
