use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::{any_over_body, any_over_expr};
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Arguments, DictItem, Expr, ExprCall, Operator};
use ruff_text_size::{Ranged, TextRange};

use super::{PlotlyCall, is_string, mapping_value, plotly_call, plotly_path};
use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{has_keyword_unpacking, last_identifier};

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/marker-size-diameter",
    name: "marker-size-diameter",
    pack: Pack::Plotly,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Let the area of a marker follow the value, and not its diameter.",
};

const UPDATE_MESSAGE: &str = "sizemode=\"diameter\" makes plotly read the size column of this px figure as the diameter of \
     each marker, where px set the area, so the area grows with the square of the value. Markers \
     of size 10 and 20 were drawn with areas of 78.5 and 314.2 square pixels, which is a Lie \
     Factor of 3 in Tufte's terms. Drop the sizemode to keep the area that px set.";

/// Check a go trace that reads the size of its markers from a column.
pub(super) fn check(checker: &mut Checker<'_>, call: &ExprCall, target: PlotlyCall<'_>) {
    let PlotlyCall::GraphObjects(
        "Scatter" | "Scatter3d" | "Scattercarpet" | "Scattergeo" | "Scattergl" | "Scattermap"
        | "Scatterpolar" | "Scatterpolargl" | "Scattersmith" | "Scatterternary" | "Splom",
    ) = target
    else {
        return;
    };
    let arguments = &call.arguments;
    let nested = arguments
        .find_keyword("marker")
        .and_then(|marker| size_in_marker(checker, &marker.value));
    let direct = arguments
        .find_keyword("marker_size")
        .map(|size| &size.value);
    let Some(size) = [nested, direct]
        .into_iter()
        .flatten()
        .find(|size| is_data_size(arguments, size))
    else {
        return;
    };
    if has_keyword_unpacking(arguments) || names_other_size_mode(checker) {
        return;
    }
    let message = format!(
        "plotly reads {} as the diameter of each marker, so the area grows with the square of the \
         value. Markers of size 10 and 20 were drawn with areas of 78.5 and 314.2 square pixels, \
         which is a Lie Factor of 3 in Tufte's terms. Add sizemode=\"area\" and sizeref=2 * \
         max(size) / largest_diameter ** 2 to the marker.",
        checker.slice(size)
    );
    checker.report(&RULE, call.range(), message);
}

/// Check a call of `update_traces` that turns the size mode of a px figure back.
pub fn check_update(checker: &mut Checker<'_>, call: &ExprCall) {
    let mut modes = Vec::new();
    collect_keyword_modes(checker, call, &mut modes);
    let mut collector = UpdateModeCollector {
        checker,
        modes: &mut modes,
    };
    for argument in call.arguments.iter_source_order() {
        ruff_python_ast::visitor::Visitor::visit_expr(&mut collector, argument.value());
    }
    if modes.is_empty() || !draws_sized_markers(checker) {
        return;
    }
    for (range, edit) in modes {
        let fix = edit.map(Fix::unsafe_edit);
        checker.report_full(&RULE, RULE.severity, range, UPDATE_MESSAGE, fix);
    }
}

struct UpdateModeCollector<'a, 'ast> {
    checker: &'a Checker<'ast>,
    modes: &'a mut Vec<(TextRange, Option<Edit>)>,
}

impl<'a> ruff_python_ast::visitor::Visitor<'a> for UpdateModeCollector<'_, '_> {
    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Call(inner) => {
                // Nested `update_traces(...)` calls are visited directly by `Checker`.
                if matches!(
                    inner.func.as_ref(),
                    Expr::Attribute(attr) if attr.attr.as_str() == "update_traces"
                ) {
                    return;
                }
                collect_keyword_modes(self.checker, inner, self.modes);
            }
            Expr::Dict(dict) => self.modes.extend(
                dict.items
                    .iter()
                    .filter(|item| {
                        item.key
                            .as_ref()
                            .is_some_and(|key| is_string(key, "sizemode"))
                            && is_string(&item.value, "diameter")
                    })
                    .map(|item| (item.range(), remove_pair(self.checker, item))),
            ),
            _ => {}
        }
        ruff_python_ast::visitor::walk_expr(self, expr);
    }
}

fn collect_keyword_modes(
    checker: &Checker<'_>,
    call: &ExprCall,
    modes: &mut Vec<(TextRange, Option<Edit>)>,
) {
    for keyword in &call.arguments.keywords {
        if matches!(keyword.arg.as_deref(), Some("marker_sizemode" | "sizemode"))
            && is_string(&keyword.value, "diameter")
        {
            let edit = remove_keyword_argument(
                &call.arguments,
                keyword,
                checker.tokens(),
                checker.source(),
            );
            modes.push((keyword.range(), edit));
        }
    }
}

/// Remove an entry of a `{...}` literal with one of the commas next to it.
fn remove_pair(checker: &Checker<'_>, item: &DictItem) -> Option<Edit> {
    let range = item.range();
    if checker.indexer().comment_ranges().intersects(range) {
        return None;
    }
    let is_code = |kind: TokenKind| kind != TokenKind::NonLogicalNewline;
    let tokens = checker.tokens();
    let before = tokens
        .before(range.start())
        .iter()
        .rfind(|token| is_code(token.kind()))?;
    let mut following = tokens.after(range.end()).iter();
    let after = following.find(|token| is_code(token.kind()))?;
    // Any other token, such as a comment or a parenthesis, would be left behind.
    let removed = match (before.kind(), after.kind()) {
        (TokenKind::Comma, TokenKind::Comma | TokenKind::Rbrace) => {
            TextRange::new(before.start(), range.end())
        }
        (TokenKind::Lbrace, TokenKind::Comma) => {
            TextRange::new(range.start(), following.next()?.start())
        }
        (TokenKind::Lbrace, TokenKind::Rbrace) => range,
        _ => return None,
    };
    Some(Edit::range_deletion(removed))
}

/// The size in `dict(size=...)`, `{"size": ...}` or `go.scatter.Marker(size=...)`.
fn size_in_marker<'e>(checker: &Checker<'_>, marker: &'e Expr) -> Option<&'e Expr> {
    if let Expr::Call(call) = marker
        && plotly_path(checker, &call.func).is_some_and(|path| {
            matches!(
                path.segments(),
                ["plotly", "graph_objects" | "graph_objs", _, "Marker"]
            )
        })
    {
        return call.arguments.find_keyword("size").map(|size| &size.value);
    }
    mapping_value(checker, marker, "size")
}

/// Returns `true` if `size` takes a column by name from an object that the same trace reads a
/// coordinate from, and nothing shows that the column was made for the markers.
fn is_data_size(arguments: &Arguments, size: &Expr) -> bool {
    let is_source = |object: &Expr| {
        matches!(object, Expr::Name(name) if arguments.keywords.iter().any(|keyword| {
            keyword.arg.as_deref().is_some_and(is_coordinate)
                && any_over_expr(&keyword.value, |expr| {
                    matches!(expr, Expr::Name(read) if read.id == name.id)
                })
        }))
    };
    let mut callee = None;
    let reads_column = any_over_expr(size, |expr| match expr {
        Expr::Call(call) => {
            callee = Some(call.func.range());
            false
        }
        Expr::Subscript(subscript) => {
            column_names(&subscript.slice).next().is_some() && any_over_expr(expr, is_source)
        }
        Expr::Attribute(attr) => {
            callee != Some(attr.range())
                && is_source(&attr.value)
                && !is_pandas_property(attr.attr.as_str())
        }
        _ => false,
    });
    reads_column
        && !matches!(
            size,
            Expr::List(_) | Expr::ListComp(_) | Expr::Tuple(_) | Expr::Dict(_)
        )
        && !any_over_expr(size, is_made_for_markers)
}

/// Returns `true` for a choice of sizes, a root, power or logarithm, and a column named as a size.
fn is_made_for_markers(expr: &Expr) -> bool {
    match expr {
        Expr::If(_) => true,
        Expr::BinOp(operation) => operation.op == Operator::Pow,
        Expr::Call(call) => matches!(
            last_identifier(&call.func),
            Some(
                "sqrt"
                    | "cbrt"
                    | "power"
                    | "float_power"
                    | "pow"
                    | "log"
                    | "log2"
                    | "log10"
                    | "log1p"
            )
        ),
        Expr::Attribute(attr) => {
            matches!(attr.attr.as_str(), "where" | "select" | "map" | "apply")
                || is_size_name(attr.attr.as_str())
        }
        Expr::Subscript(subscript) => column_names(&subscript.slice).any(is_size_name),
        _ => false,
    }
}

/// The names in a subscript such as `"pop"`, or `:, "pop"` after `loc`.
fn column_names(slice: &Expr) -> impl Iterator<Item = &str> {
    let keys = match slice {
        Expr::Tuple(keys) => &*keys.elts,
        key => std::slice::from_ref(key),
    };
    keys.iter()
        .filter_map(|key| Some(key.as_string_literal_expr()?.value.to_str()))
}

fn is_size_name(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "size"
            | "sizes"
            | "markersize"
            | "marker_size"
            | "bubblesize"
            | "bubble_size"
            | "pointsize"
            | "point_size"
            | "dotsize"
            | "dot_size"
            | "scaledsize"
            | "scaled_size"
            | "sizescaled"
            | "size_scaled"
            | "sizepx"
            | "size_px"
    )
}

fn is_coordinate(name: &str) -> bool {
    matches!(
        name,
        "x" | "y"
            | "z"
            | "lon"
            | "lat"
            | "r"
            | "theta"
            | "a"
            | "b"
            | "c"
            | "real"
            | "imag"
            | "locations"
    )
}

/// Returns `true` for an attribute of a data frame that is not a column.
fn is_pandas_property(name: &str) -> bool {
    matches!(
        name,
        "T" | "array"
            | "at"
            | "attrs"
            | "axes"
            | "columns"
            | "dtype"
            | "dtypes"
            | "empty"
            | "flags"
            | "hasnans"
            | "iat"
            | "iloc"
            | "index"
            | "is_monotonic_decreasing"
            | "is_monotonic_increasing"
            | "is_unique"
            | "loc"
            | "name"
            | "nbytes"
            | "ndim"
            | "shape"
            | "size"
            | "style"
            | "values"
    )
}

/// Returns `true` if the file names a size mode in any other way than `sizemode="diameter"`,
/// because the mode can be set on the figure after the trace is built.
fn names_other_size_mode(checker: &Checker<'_>) -> bool {
    let tokens = checker.tokens();
    tokens.iter().any(|token| {
        if !matches!(
            token.kind(),
            TokenKind::Identifier | TokenKind::String | TokenKind::FStringMiddle
        ) || !checker.slice(token).contains("sizemode")
        {
            return false;
        }
        let mut following = tokens
            .after(token.end())
            .iter()
            .filter(|token| !token.kind().is_trivia());
        let sets_diameter = following
            .next()
            .is_some_and(|token| matches!(token.kind(), TokenKind::Equal | TokenKind::Colon))
            && following.next().is_some_and(|token| {
                matches!(
                    checker.slice(token).trim_start_matches(char::is_alphabetic),
                    "\"diameter\"" | "'diameter'"
                )
            })
            && following.next().is_some_and(|token| {
                matches!(
                    token.kind(),
                    TokenKind::Comma | TokenKind::Rpar | TokenKind::Rbrace
                )
            });
        !sets_diameter
    })
}

/// Returns `true` if the file draws a px figure whose markers take their size from a column.
fn draws_sized_markers(checker: &Checker<'_>) -> bool {
    any_over_body(checker.module_body(), |expr| {
        let Expr::Call(call) = expr else {
            return false;
        };
        let Expr::Attribute(callee) = &*call.func else {
            return false;
        };
        call.arguments.find_keyword("size").is_some()
            && matches!(
                plotly_call(checker, callee, &call.arguments),
                Some(PlotlyCall::Express(
                    "scatter"
                        | "scatter_3d"
                        | "scatter_geo"
                        | "scatter_map"
                        | "scatter_mapbox"
                        | "scatter_matrix"
                        | "scatter_polar"
                        | "scatter_ternary"
                ))
            )
    })
}
