use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use super::replace_keyword_value;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "shap/beeswarm-ax-with-plot-size",
    name: "beeswarm-ax-with-plot-size",
    pack: Pack::Shap,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass `plot_size=None` with `ax=` in `shap.plots.beeswarm()`.",
};

const MESSAGE: &str = "shap.plots.beeswarm() raises ValueError when ax= is passed without plot_size=None because plot_size defaults to 'auto'. Pass plot_size=None and set the size on the matplotlib Figure instead.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let arguments = &call.arguments;
    let Some(ax) = arguments.find_keyword("ax") else {
        return;
    };
    let plot_size = arguments.find_keyword("plot_size");
    if ax.value.is_none_literal_expr()
        || plot_size.is_some_and(|keyword| keyword.value.is_none_literal_expr())
        || arguments
            .keywords
            .iter()
            .any(|keyword| keyword.arg.is_none())
    {
        return;
    }
    let fix = match plot_size {
        Some(keyword) => replace_keyword_value(checker, keyword, "None"),
        None => Some(Fix::unsafe_edit(Edit::insertion(
            ", plot_size=None".to_owned(),
            ax.end(),
        ))),
    };
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}
