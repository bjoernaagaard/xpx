use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/regression-outlier-column-name",
    name: "regression-outlier-column-name",
    pack: Pack::Sklego,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "A named target stays among the features of RegressionOutlierDetector.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(column) = call.arguments.find_argument_value("column", 1) else {
        return;
    };
    if !matches!(
        column,
        Expr::StringLiteral(_) | Expr::FString(_) | Expr::BytesLiteral(_)
    ) {
        return;
    }
    let message = "RegressionOutlierDetector with a column name keeps the target among the features, so the inner model predicts the target from itself. With 10 planted outliers it fitted the coefficients 0, 0 and 1 and flagged 11 rows, where column=2 on df.to_numpy() flagged the 10 planted rows. Pass the position of the column and fit on a NumPy array.";
    let fix = use_position(checker, call, column);
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

fn use_position(checker: &Checker<'_>, call: &ExprCall, column: &Expr) -> Option<Fix> {
    let mut parents = checker.semantic().current_expressions().skip(1);
    let Expr::Attribute(method) = parents.next()? else {
        return None;
    };
    let Expr::Call(fit) = parents.next()? else {
        return None;
    };
    if method.attr.as_str() != "fit"
        || method.value.range() != call.range()
        || fit.func.range() != method.range()
    {
        return None;
    }
    // Looking up the column repeats the frame expression. Only repeat a name.
    let frame @ Expr::Name(_) = fit.arguments.find_argument_value("X", 0)? else {
        return None;
    };
    let name = checker.slice(frame);
    Some(Fix::unsafe_edits(
        Edit::range_replacement(
            format!("{name}.columns.get_loc({})", checker.slice(column)),
            column.range(),
        ),
        [Edit::range_replacement(
            format!("{name}.to_numpy()"),
            frame.range(),
        )],
    ))
}
