use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::{PlotlyCall, rename_callee};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/polar-bar-area",
    name: "polar-bar-area",
    pack: Pack::Plotly,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Draw values as the length of a bar, and not as the radius of a wedge.",
};

const MESSAGE: &str = "A polar bar is a wedge whose radius follows the value, so its area grows with the square. \
     Wedges for 1, 2, 3 and 4 were drawn with areas in the ratio 1, 4, 9 and 16, which is a Lie \
     Factor of 3 in Tufte's terms. Draw the same values with px.bar, where the length of a bar \
     follows the value.";

/// Check a call that draws polar bars.
pub(super) fn check(checker: &mut Checker<'_>, call: &ExprCall, target: PlotlyCall<'_>) {
    let fix = match target {
        // The first argument is the data frame in both functions, and the second is not.
        PlotlyCall::Express("bar_polar") => matches!(&*call.arguments.args, [] | [_])
            .then(|| straight_bars(call, "bar", express_keyword)),
        PlotlyCall::GraphObjects("Barpolar") => call
            .arguments
            .args
            .is_empty()
            .then(|| straight_bars(call, "Bar", trace_keyword)),
        _ => return,
    };
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix.flatten());
}

/// Rename the call and its arguments, if each argument has a counterpart on straight bars.
fn straight_bars(
    call: &ExprCall,
    function: &str,
    counterpart: fn(&str) -> Option<&str>,
) -> Option<Fix> {
    if call.arguments.args.iter().any(Expr::is_starred_expr) {
        return None;
    }
    let mut renames = Vec::new();
    for keyword in &call.arguments.keywords {
        let name = keyword.arg.as_ref()?;
        let renamed = counterpart(name.as_str())?;
        if renamed != name.as_str() {
            if call
                .arguments
                .keywords
                .iter()
                .any(|other| other.arg.as_deref() == Some(renamed))
            {
                return None;
            }
            renames.push(Edit::range_replacement(renamed.to_owned(), name.range()));
        }
    }
    Some(Fix::unsafe_edits(rename_callee(call, function)?, renames))
}

/// The argument of `px.bar` for an argument of `px.bar_polar`.
fn express_keyword(name: &str) -> Option<&str> {
    match name {
        "r" => Some("y"),
        "theta" => Some("x"),
        "range_r" => Some("range_y"),
        "log_r" => Some("log_y"),
        "barnorm" | "direction" | "range_theta" | "start_angle" => None,
        _ => Some(name),
    }
}

/// The argument of `go.Bar` for an argument of `go.Barpolar`. A hover text can name `r`, and
/// `go.Bar` writes `text` on the bars.
fn trace_keyword(name: &str) -> Option<&str> {
    match name {
        "r" => Some("y"),
        "theta" => Some("x"),
        "r0" => Some("y0"),
        "dr" => Some("dy"),
        "theta0" => Some("x0"),
        "dtheta" => Some("dx"),
        "rsrc" | "thetasrc" | "thetaunit" | "subplot" | "text" | "hoverinfo" | "hovertemplate" => {
            None
        }
        _ => Some(name),
    }
}
