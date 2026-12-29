use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;
use std::fmt::Write;

use super::{argument_text, replacement_name};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/legacy-interpolate",
    name: "legacy-interpolate",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace legacy interpolation calls with modern spline and RBF APIs.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, member: &str) {
    let advice = match member {
        "interp1d" => {
            "Use make_interp_spline(x, y, k=1, axis=-1) for linear interpolation. \
                 Outside the data it extrapolates, where interp1d raises and numpy.interp \
                 repeats the end value."
        }
        "Rbf" => "Use RBFInterpolator with one (n, d) array of points on SciPy 1.7 or later.",
        "UnivariateSpline" | "splrep" => {
            "Use make_splrep on SciPy 1.15 or later. It returns a BSpline."
        }
        "InterpolatedUnivariateSpline" => "Use make_interp_spline, which returns a BSpline.",
        "LSQUnivariateSpline" => {
            "Use make_lsq_spline with the full knot vector, including boundary knots."
        }
        "splprep" => {
            "Use make_splprep on SciPy 1.15 or later. It returns a BSpline and \
                 parameter values."
        }
        "splev" => "Call a BSpline directly, replacing der=n with nu=n.",
        "splint" => "Call the integrate method of a BSpline.",
        "sproot" => "Use PPoly.from_spline(spl).roots().",
        "spalde" => "Evaluate the derivatives of a BSpline.",
        "splder" => "Call the derivative method of a BSpline.",
        "splantider" => "Call the antiderivative method of a BSpline.",
        _ => return,
    };
    let fix = if super::rewriteable_call(checker, call) {
        rewrite(checker, call, member)
    } else {
        None
    };
    checker.report_full(
        RULE.bounded(
            match member {
                "Rbf" => Some("1.7"),
                "UnivariateSpline" | "splrep" | "splprep" => Some("1.15"),
                _ => None,
            },
            None,
        ),
        RULE.severity,
        call.range(),
        format!("SciPy marks interpolate.{member} as legacy. {advice}"),
        fix,
    );
}

fn rewrite<'a>(checker: &Checker<'a>, call: &'a ExprCall, member: &str) -> Option<Fix> {
    let args = &call.arguments;
    let text = |expr: &Expr| argument_text(checker, call, expr);
    let name = |new: &str| replacement_name(checker, call, "scipy.interpolate", new);
    let (replacement, import) = match (member, &*args.args) {
        ("interp1d", [x, y]) => {
            let (func, import) = name("make_interp_spline")?;
            let mut axis = "-1";
            let mut degree = 1;
            for kw in &args.keywords {
                match kw.arg.as_deref()? {
                    "kind" => {
                        degree = match kw.value.as_string_literal_expr()?.value.to_str() {
                            "linear" | "slinear" => 1,
                            "quadratic" => 2,
                            "cubic" => 3,
                            _ => return None,
                        }
                    }
                    "axis" => axis = super::keyword_value(checker, kw),
                    _ => return None,
                }
            }
            (
                format!("{func}({}, {}, k={degree}, axis={axis})", text(x), text(y)),
                import,
            )
        }
        ("Rbf", [x, y]) if args.keywords.is_empty() && x.is_name_expr() => {
            let (func, import) = name("RBFInterpolator")?;
            (format!("{func}({}[:, None], {})", text(x), text(y)), import)
        }
        // LSQUnivariateSpline supplies interior knots. make_lsq_spline needs both
        // endpoints repeated k + 1 times, four times for the default cubic.
        ("LSQUnivariateSpline", [x, y, knots]) if args.keywords.is_empty() && x.is_name_expr() => {
            let (func, import) = name("make_lsq_spline")?;
            let x = text(x);
            let y = text(y);
            let knots = text(knots);
            (
                format!("{func}({x}, {y}, [{x}[0]] * 4 + [*({knots})] + [{x}[-1]] * 4)"),
                import,
            )
        }
        ("InterpolatedUnivariateSpline" | "UnivariateSpline" | "splrep", [x, y]) => {
            let interpolating = member == "InterpolatedUnivariateSpline";
            let (func, import) = name(if interpolating {
                "make_interp_spline"
            } else {
                "make_splrep"
            })?;
            let mut out = format!("{func}({}, {}", text(x), text(y));
            for kw in &args.keywords {
                match kw.arg.as_deref()? {
                    "k" => {}
                    "w" | "s" if !interpolating => {}
                    _ => return None,
                }
                write!(out, ", {}", checker.slice(kw)).ok()?;
            }
            if member == "UnivariateSpline" && args.find_keyword("s").is_none() {
                if !x.is_name_expr() || !checker.semantic().has_builtin_binding("len") {
                    return None;
                }
                write!(out, ", s=len({})", text(x)).ok()?;
            }
            out.push(')');
            (out, import)
        }
        ("splprep", [_])
            if args.keywords.iter().all(|kw| {
                matches!(
                    kw.arg.as_deref(),
                    Some("w" | "u" | "ub" | "ue" | "k" | "s" | "t" | "nest")
                )
            }) =>
        {
            let (func, import) = name("make_splprep")?;
            (format!("{func}{}", checker.slice(args)), import)
        }
        ("sproot", [spline]) if args.keywords.is_empty() => {
            let (func, import) = name("PPoly")?;
            (
                format!("{func}.from_spline({}).roots()", text(spline)),
                import,
            )
        }
        _ => spline_method(checker, call, member)?,
    };
    Some(Fix::unsafe_edits(
        super::call_edit(checker, call.range(), replacement),
        import,
    ))
}

fn spline_method<'a>(
    checker: &Checker<'a>,
    call: &'a ExprCall,
    member: &str,
) -> Option<(String, Option<Edit>)> {
    let args = &call.arguments;
    let text = |expr: &Expr| argument_text(checker, call, expr);
    let (spline, suffix) = match (member, &*args.args) {
        ("spalde", [x, spline]) if args.keywords.is_empty() && x.is_name_expr() => {
            if !checker.all_assignments_match(spline, |value| produces_spline(checker, value))
                || !checker.semantic().has_builtin_binding("range")
            {
                return None;
            }
            let (np, import) = super::numpy_namespace(checker, call.start())?;
            let spline = checker.slice(spline);
            let x = checker.slice(x);
            if [x, spline].contains(&"order") {
                return None;
            }
            let out = format!(
                "{np}.asarray([{spline}({x}, nu=order) for order in range({spline}.k + 1)])"
            );
            return Some((out, import));
        }
        ("splev", [x, tck]) if args.keywords.is_empty() => (tck, format!("({})", text(x))),
        ("splev", [x, tck]) if args.keywords.len() == 1 => {
            let der = args.find_keyword("der")?;
            (
                tck,
                format!("({}, nu={})", text(x), super::keyword_value(checker, der)),
            )
        }
        ("splev", [x, tck, der]) if args.keywords.is_empty() => {
            (tck, format!("({}, nu={})", text(x), text(der)))
        }
        ("splint", [a, b, tck]) if args.keywords.is_empty() => {
            (tck, format!(".integrate({}, {})", text(a), text(b)))
        }
        ("splder" | "splantider", [tck, rest @ ..])
            if rest.len() <= 1 && args.keywords.is_empty() =>
        {
            let method = if member == "splder" {
                "derivative"
            } else {
                "antiderivative"
            };
            (tck, format!(".{method}({})", rest.first().map_or("", text)))
        }
        _ => return None,
    };
    if checker.all_assignments_match(spline, |value| produces_spline(checker, value)) {
        return Some((format!("{}{suffix}", text(spline)), None));
    }
    // A named result may be a tuple, a spline or (with full_output) a larger tuple.
    // Avoid assuming a representation for assignments we could not convert.
    if checker.all_assignments_match(spline, |_| true)
        || !matches!(spline, Expr::Tuple(_) | Expr::Name(_))
    {
        return None;
    }
    let (func, import) = replacement_name(checker, call, "scipy.interpolate", "BSpline")?;
    Some((format!("{func}(*{}){suffix}", text(spline)), import))
}

fn produces_spline(checker: &Checker<'_>, value: &Expr) -> bool {
    let Expr::Call(origin) = value else {
        return false;
    };
    if !checker.resolves_unambiguously_to_module(&origin.func, "scipy") {
        return false;
    }
    let Some(name) = checker.semantic().resolve_qualified_name(&origin.func) else {
        return false;
    };
    match name.segments() {
        [
            "scipy",
            "interpolate",
            "BSpline" | "make_splrep" | "make_interp_spline",
        ] => true,
        ["scipy", "interpolate", "splrep"] => {
            super::rewriteable_call(checker, origin)
                && origin.arguments.args.len() == 2
                && origin
                    .arguments
                    .keywords
                    .iter()
                    .all(|kw| matches!(kw.arg.as_deref(), Some("k" | "w" | "s")))
                && replacement_name(checker, origin, "scipy.interpolate", "make_splrep").is_some()
        }
        _ => false,
    }
}
