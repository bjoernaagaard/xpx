use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::any_over_body;
use ruff_python_ast::{Arguments, Expr, ExprCall, ExprContext, Keyword, Operator};
use ruff_text_size::Ranged;

use super::{PlotlyCall, has_unpacked_keywords, is_number, is_string, last_name, rename_callee};
use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/three-d-for-two-d",
    name: "three-d-for-two-d",
    pack: Pack::Plotly,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Draw two variables in 2D, and not in a scene without a third.",
};

/// Check a 3D scatter or line for a third variable.
pub fn check(checker: &mut Checker<'_>, call: &ExprCall, target: PlotlyCall<'_>) {
    let (flat, has_positional_z) = match target {
        // The fourth argument by position is z, after the data frame, x and y.
        PlotlyCall::Express("scatter_3d") => ("scatter", call.arguments.args.len() >= 4),
        PlotlyCall::Express("line_3d") => ("line", call.arguments.args.len() >= 4),
        PlotlyCall::GraphObjects("Scatter3d") => ("Scatter", false),
        _ => return,
    };
    if !has_positional_z && lacks_z(&call.arguments) && !sets_z_later(checker) {
        report_missing_z(checker, call, flat);
    } else {
        check_constant(checker, call, flat);
    }
}

fn report_missing_z(checker: &mut Checker<'_>, call: &ExprCall, flat: &str) {
    let is_flat = !call.arguments.keywords.iter().any(is_3d_only);
    let advice = if is_flat {
        "Draw the two variables in 2D, with px.scatter for px.scatter_3d, px.line for px.line_3d \
         and go.Scatter for go.Scatter3d."
    } else {
        "Draw two variables with px.scatter or px.line."
    };
    let message = format!(
        "This 3D trace has x and y but no z, and plotly draws nothing for it. The trace resolved \
         to visible=False in an empty scene. Tufte asks that a chart show no more dimensions than \
         the data has. {advice}"
    );
    let fix = is_flat
        .then(|| rename_callee(call, flat))
        .flatten()
        .map(Fix::unsafe_edit);
    checker.report_full(&RULE, Severity::Error, call.range(), message, fix);
}

/// Report an axis that has the same value for each point.
fn check_constant(checker: &mut Checker<'_>, call: &ExprCall, flat: &str) {
    let arguments = &call.arguments;
    let Some((axis, value)) = arguments.keywords.iter().find_map(|keyword| {
        let axis = keyword
            .arg
            .as_deref()
            .filter(|name| matches!(*name, "x" | "y" | "z"))?;
        let is_constant = repeated_item(&keyword.value).is_some_and(is_number)
            || is_numpy_constant(checker, &keyword.value);
        is_constant.then_some((axis, &keyword.value))
    }) else {
        return;
    };
    let fix = drop_constant_z(checker, arguments)
        .and_then(|removal| Some(Fix::unsafe_edits(rename_callee(call, flat)?, [removal])));
    let advice = if fix.is_some() {
        "Draw the two variables in 2D, as px.scatter(x=..., y=...) or go.Scatter(x=..., y=...) does."
    } else {
        "Draw the two variables with px.scatter or go.Scatter."
    };
    let message = format!(
        "{axis}={} is the same for every point, so the points lie on one plane and the third axis \
         shows no data. Tufte asks that a chart show no more dimensions than the data has. {advice}",
        checker.slice(value)
    );
    checker.report_full(&RULE, Severity::Warning, call.range(), message, fix);
}

/// Remove a constant `z`, if `x` and `y` vary and no other argument needs a scene.
fn drop_constant_z(checker: &Checker<'_>, arguments: &Arguments) -> Option<Edit> {
    let is_constant = |axis: &str| {
        arguments.find_keyword(axis).map(|keyword| {
            repeated_item(&keyword.value).is_some() || is_numpy_constant(checker, &keyword.value)
        })
    };
    let has_flat_arguments = is_constant("x") == Some(false)
        && is_constant("y") == Some(false)
        && is_constant("z") == Some(true)
        && matches!(&*arguments.args, [] | [_])
        && !arguments.args.iter().any(Expr::is_starred_expr)
        && !has_unpacked_keywords(arguments)
        && !arguments.keywords.iter().any(is_3d_only);
    if !has_flat_arguments {
        return None;
    }
    let z = arguments.find_keyword("z")?;
    remove_keyword_argument(arguments, z, checker.tokens(), checker.source())
}

fn lacks_z(arguments: &Arguments) -> bool {
    arguments.find_keyword("x").is_some()
        && arguments.find_keyword("y").is_some()
        && arguments.find_keyword("z").is_none()
        && !has_unpacked_keywords(arguments)
}

/// Returns `true` for an argument that only a 3D trace takes.
fn is_3d_only(keyword: &Keyword) -> bool {
    keyword.arg.as_deref().is_some_and(|name| {
        [
            "error_z",
            "log_z",
            "range_z",
            "projection",
            "scene",
            "surfaceaxis",
            "surfacecolor",
            "zcalendar",
            "zhoverformat",
        ]
        .iter()
        .any(|only| {
            name.strip_prefix(only)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('_'))
        })
    })
}

/// The one item that `[item] * n` or `n * [item]` repeats.
fn repeated_item(expr: &Expr) -> Option<&Expr> {
    let Expr::BinOp(product) = expr else {
        return None;
    };
    if product.op != Operator::Mult {
        return None;
    }
    [&*product.left, &*product.right]
        .into_iter()
        .find_map(|side| match side {
            Expr::List(list) => match &*list.elts {
                [item] => Some(item),
                _ => None,
            },
            _ => None,
        })
}

fn is_numpy_constant(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    checker
        .semantic()
        .resolve_qualified_name(&call.func)
        .is_some_and(|path| {
            matches!(
                path.segments(),
                [
                    "numpy",
                    "zeros" | "ones" | "zeros_like" | "ones_like" | "full"
                ]
            )
        })
        && checker.resolves_unambiguously_to_module(&call.func, "numpy")
}

/// Returns `true` if the file sets `z` on an object, because the trace can get its `z` there.
fn sets_z_later(checker: &Checker<'_>) -> bool {
    any_over_body(checker.module_body(), |expr| match expr {
        Expr::Attribute(target) => target.ctx == ExprContext::Store && target.attr.as_str() == "z",
        Expr::Subscript(target) => {
            target.ctx == ExprContext::Store && is_string(&target.slice, "z")
        }
        Expr::Call(call) => {
            call.func.is_attribute_expr()
                && matches!(
                    last_name(&call.func),
                    Some("update_traces" | "update" | "restyle")
                )
                && call.arguments.find_keyword("z").is_some()
        }
        _ => false,
    })
}
