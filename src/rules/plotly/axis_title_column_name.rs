use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::PlotlyCall;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/axis-title-column-name",
    name: "axis-title-column-name",
    pack: Pack::Plotly,
    severity: Severity::Info,
    fix_safety: FixSafety::None,
    summary: "Name an axis in words with labels, and not by a column name that is code.",
};

/// Check a px call that titles an axis with a column name.
pub(super) fn check(checker: &mut Checker<'_>, call: &ExprCall, target: PlotlyCall<'_>) {
    let PlotlyCall::Express(
        "area" | "bar" | "box" | "density_contour" | "ecdf" | "funnel" | "histogram" | "line"
        | "line_3d" | "scatter" | "scatter_3d" | "strip" | "violin",
    ) = target
    else {
        return;
    };
    let arguments = &call.arguments;
    let Some((axis, column)) = arguments.keywords.iter().find_map(|keyword| {
        let axis = keyword.arg.as_deref().filter(|name| is_axis(name))?;
        let Expr::StringLiteral(column) = &keyword.value else {
            return None;
        };
        let column = column.value.to_str();
        is_code_name(column).then_some((axis, column))
    }) else {
        return;
    };
    if arguments.find_keyword("labels").is_some()
        || has_keyword_unpacking(arguments)
        || sets_axis_title(checker.source())
    {
        return;
    }
    let message = format!(
        "{axis}=\"{column}\" puts the column name {column} on the axis as its title. \
         px.scatter(x=\"gdpPercap\") drew the axis title \"gdpPercap\". Tufte asks for words that \
         are spelled out, and lists abbreviations that the reader has to decode as unfriendly. \
         Name the axis in words with labels={{\"{column}\": \"...\"}} in the same call."
    );
    checker.report(&RULE, call.range(), message);
}

fn is_axis(name: &str) -> bool {
    matches!(name, "x" | "y")
}

/// Returns `true` for a name such as `total_bill`, or one with a capital in a word, as `lifeExp`.
fn is_code_name(name: &str) -> bool {
    is_snake_case(name)
        || name.as_bytes().windows(3).any(|window| {
            matches!(window, [before, capital, after]
                if before.is_ascii_lowercase()
                    && capital.is_ascii_uppercase()
                    && after.is_ascii_lowercase())
        })
}

fn is_snake_case(name: &str) -> bool {
    name.starts_with(|first: char| first.is_ascii_alphabetic())
        && name.contains('_')
        && name
            .split('_')
            .all(|word| !word.is_empty() && word.bytes().all(|byte| byte.is_ascii_alphanumeric()))
}

/// Returns `true` if the file names an axis title or an axis dictionary anywhere, because the
/// title can be replaced on the figure after the call.
fn sets_axis_title(source: &str) -> bool {
    [
        "update_xaxes(",
        "update_yaxes(",
        "for_each_xaxis",
        "for_each_yaxis",
        ".title.text",
    ]
    .iter()
    .any(|mention| source.contains(mention))
        || ["xaxis", "yaxis"]
            .iter()
            .flat_map(|axis| source.match_indices(axis))
            .any(|(start, axis)| {
                let after = source[start + axis.len()..]
                    .trim_start_matches(|digit: char| digit.is_ascii_digit());
                after.starts_with("_title")
                    || is_axis_dictionary(after)
                    || (source[..start].ends_with(['"', '\'']) && is_axis_key(after))
            })
}

/// Match the rest of `xaxis=dict(...)` and `xaxis={...}`.
fn is_axis_dictionary(after: &str) -> bool {
    after.trim_start().strip_prefix('=').is_some_and(|value| {
        let value = value.trim_start();
        value.starts_with("dict(") || value.starts_with('{')
    })
}

/// Match the rest of `"xaxis": ...`.
fn is_axis_key(after: &str) -> bool {
    after
        .strip_prefix(['"', '\''])
        .is_some_and(|rest| rest.trim_start().starts_with(':'))
}
