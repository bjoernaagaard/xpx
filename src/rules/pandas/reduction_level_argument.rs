use ruff_python_ast::{Expr, ExprCall};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{Rewrite, range_in_parent, receiver_source, report_rewrite};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/reduction-level-argument",
    name: "reduction-level-argument",
    pack: Pack::Pandas,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Group by the level, because reductions lost their `level` argument.",
};

/// Check a call to a reduction, such as `df["load"].sum(level="region")`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let (Expr::Attribute(attr), Some(level)) =
        (call.func.as_ref(), call.arguments.find_keyword("level"))
    else {
        return;
    };
    let reduction = attr.attr.as_str();
    if call.arguments.len() == 1 {
        let grouped = format!(
            "{}.groupby(level={}).{reduction}()",
            receiver_source(checker, call),
            checker.slice(range_in_parent(checker, &level.value, level.into()))
        );
        let message = format!(
            "The level argument of {reduction} was removed and raises TypeError on pandas 3. \
             Write {grouped}."
        );
        // `level=None` was the default, and `groupby` needs a level.
        let rewrite = (!level.value.is_none_literal_expr()).then(|| Rewrite::from(grouped));
        report_rewrite(checker, &RULE, call, message, rewrite);
    } else {
        let message = format!(
            "The level argument of {reduction} was removed and raises TypeError on pandas 3. \
             Group by the level first, as in df.groupby(level=0).{reduction}()."
        );
        report_rewrite(checker, &RULE, call, message, None);
    }
}
