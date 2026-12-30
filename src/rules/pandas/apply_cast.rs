use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{Rewrite, ValueCallback, receiver_source, report_rewrite};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/apply-cast",
    name: "apply-cast",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace `apply(int)` and `map(float)` with `astype` on the whole column.",
};

pub(super) fn check<'a>(checker: &mut Checker<'a>, site: &ValueCallback<'a>) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(function) = site.function() else {
        return;
    };
    let Some(target) = ["int", "float"]
        .into_iter()
        .find(|name| checker.semantic().match_builtin_expr(function, name))
    else {
        return;
    };
    if !site.runs_per_value() {
        return;
    }
    let text = format!("{}.astype({target})", receiver_source(checker, site.call));
    let message = format!("This calls {target} once per value. Write {text} on the whole column.");
    report_rewrite(
        checker,
        &RULE,
        site.call,
        message,
        Some(Rewrite::from(text)),
    );
}
