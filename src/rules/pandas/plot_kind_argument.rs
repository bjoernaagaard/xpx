use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::is_proven_pandas_receiver;
use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/plot-kind-argument",
    name: "plot-kind-argument",
    pack: Pack::Pandas,
    severity: Severity::Info,
    fix_safety: FixSafety::Mixed,
    summary: "Call the plot method of the kind, such as `df.plot.bar(...)`.",
};

/// Check `df.plot(kind="bar", x="team", y="score")`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let (Expr::Attribute(plot), Some(keyword)) =
        (call.func.as_ref(), call.arguments.find_keyword("kind"))
    else {
        return;
    };
    let Expr::StringLiteral(kind) = &keyword.value else {
        return;
    };
    let kind = kind.value.to_str();
    // These methods take `x` and `y` first, as `plot` does. The others start with an option.
    let starts_with_axes = matches!(
        kind,
        "line" | "bar" | "barh" | "area" | "scatter" | "hexbin"
    );
    let has_method = starts_with_axes || matches!(kind, "box" | "hist" | "kde" | "density" | "pie");
    if plot.attr.as_str() != "plot" || !has_method {
        return;
    }
    let safe = is_proven_pandas_receiver(checker, &plot.value);
    let fix = (starts_with_axes || call.arguments.args.is_empty())
        .then(|| {
            remove_keyword_argument(&call.arguments, keyword, checker.tokens(), checker.source())
        })
        .flatten()
        .map(|removal| {
            let insert = Edit::insertion(format!(".{kind}"), plot.end());
            if safe {
                Fix::safe_edits(insert, [removal])
            } else {
                Fix::unsafe_edits(insert, [removal])
            }
        });
    let message = format!(
        "The plot accessor has a method for each kind. Write {}.{kind}(...), which draws the same \
         figure.",
        checker.slice(plot)
    );
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}
