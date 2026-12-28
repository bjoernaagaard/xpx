use std::fmt::Write as _;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    has_comment, isolated_module_member, lists_every_argument, qualified_in, single_index,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/matplotlib-on-frame",
    name: "matplotlib-on-frame",
    pack: Pack::Pandas,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Draw frame columns with plotly, so that the plotly rules check the figure.",
};

/// Check a call such as `plt.scatter(df["a"], df["b"])` or `sns.histplot(data=df, x="a")`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(chart) =
        Chart::from_pyplot(checker, call).or_else(|| Chart::from_seaborn(checker, call))
    else {
        return;
    };
    let fix = chart
        .options
        .filter(|_| !has_comment(checker, call.range()))
        .and_then(|options| {
            let (function, import) =
                isolated_module_member(checker, "plotly.express", "px", chart.kind)?;
            Some(
                Fix::unsafe_edits(
                    Edit::range_replacement(
                        format!("{function}({}{options})", chart.frame),
                        call.range(),
                    ),
                    import.edit,
                )
                .isolate(import.isolation),
            )
        });
    checker.report_full(&RULE, RULE.severity, call.range(), chart.message, fix);
}

/// A chart of one frame.
struct Chart<'a> {
    frame: &'a str,
    /// The function of `plotly.express`.
    kind: &'static str,
    message: String,
    /// The arguments after the frame, or `None` if plotly has no equal for one of them.
    options: Option<String>,
}

impl<'a> Chart<'a> {
    fn from_pyplot(checker: &Checker<'a>, call: &'a ExprCall) -> Option<Self> {
        let name = qualified_in(checker, &call.func, "matplotlib")?;
        let ["matplotlib", "pyplot", function] = name.segments() else {
            return None;
        };
        let arguments = &call.arguments;
        let (frame, x) = arguments.args.first().and_then(frame_column)?;
        let x = checker.slice(x);
        if *function == "hist" {
            let options = (arguments.args.len() == 1 && lists_every_argument(arguments))
                .then(|| Some(format!(", x={x}{}", bin_count(checker, call)?)))
                .flatten();
            return Some(Self {
                frame,
                kind: "histogram",
                message: format!(
                    "This draws a column of {frame} with matplotlib. Write px.histogram({frame}, \
                     x={x}) (or set pd.options.plotting.backend = \"plotly\" and call \
                     {frame}.plot.hist(x={x})) so xpd checks the plotly figure with its plotly \
                     rules. plotly takes nbins= where matplotlib takes bins=."
                ),
                options,
            });
        }
        let kind = match *function {
            "plot" => "line",
            "scatter" => "scatter",
            "bar" => "bar",
            _ => return None,
        };
        let (other, y) = arguments.args.get(1).and_then(frame_column)?;
        if other != frame {
            return None;
        }
        let y = checker.slice(y);
        // A third position is a format, a size, a width or the next line.
        let options = (arguments.args.len() == 2 && lists_every_argument(arguments))
            .then(|| format!(", x={x}, y={y}"));
        Some(Self {
            frame,
            kind,
            message: format!(
                "This draws two columns of {frame} with matplotlib. Write px.{kind}({frame}, \
                 x={x}, y={y}) (or set pd.options.plotting.backend = \"plotly\" and call \
                 {frame}.plot.{kind}(x={x}, y={y})) so xpd checks the plotly figure with its \
                 plotly rules."
            ),
            options,
        })
    }

    fn from_seaborn(checker: &Checker<'a>, call: &'a ExprCall) -> Option<Self> {
        let name = qualified_in(checker, &call.func, "seaborn")?;
        let kind = match name.segments() {
            ["seaborn", "scatterplot"] => "scatter",
            ["seaborn", "histplot"] => "histogram",
            ["seaborn", "boxplot"] => "box",
            _ => return None,
        };
        let data = &call.arguments.find_keyword("data")?.value;
        let frame = data.as_name_expr()?.id.as_str();
        Some(Self {
            frame,
            kind,
            message: format!(
                "seaborn draws {frame} with matplotlib. Write px.{kind}({frame}, ...) (or set \
                 pd.options.plotting.backend = \"plotly\" and use {frame}.plot) so xpd checks the \
                 plotly figure with its plotly rules. Pass x= and y= as they are, and pass the hue \
                 column as color=."
            ),
            options: seaborn_options(checker, call, kind),
        })
    }
}

/// `df` and `"a"` in `df["a"]`.
fn frame_column(expr: &Expr) -> Option<(&str, &Expr)> {
    let (frame, column) = single_index(expr)?;
    let frame = frame.as_name_expr()?.id.as_str();
    matches!(column, Expr::StringLiteral(_) | Expr::FString(_)).then_some((frame, column))
}

fn seaborn_options(checker: &Checker<'_>, call: &ExprCall, kind: &str) -> Option<String> {
    let arguments = &call.arguments;
    let has = |name: &str| arguments.find_keyword(name).is_some();
    let is_histogram = kind == "histogram";
    // With both, seaborn counts the pairs of values and plotly adds up `y`.
    if !arguments.args.is_empty()
        || !lists_every_argument(arguments)
        || (is_histogram && has("x") && has("y"))
    {
        return None;
    }
    let mut options = String::new();
    for keyword in &arguments.keywords {
        let name = match keyword.arg.as_deref() {
            Some(axis @ ("x" | "y")) => axis,
            Some("hue") => "color",
            _ => continue,
        };
        write!(
            options,
            ", {name}={}",
            checker.slice(super::range_in_parent(
                checker,
                &keyword.value,
                keyword.into()
            ))
        )
        .ok()?;
    }
    if is_histogram {
        options.push_str(&bin_count(checker, call)?);
    }
    Some(options)
}

/// `, nbins=4` for `bins=4`. Plotly takes a number of bins and no edges.
fn bin_count(checker: &Checker<'_>, call: &ExprCall) -> Option<String> {
    let Some(bins) = call.arguments.find_keyword("bins") else {
        return Some(String::new());
    };
    let is_count = match &bins.value {
        Expr::NumberLiteral(number) => matches!(number.value, Number::Int(_)),
        Expr::Name(_) | Expr::Attribute(_) => true,
        _ => false,
    };
    is_count.then(|| format!(", nbins={}", checker.slice(&bins.value)))
}
