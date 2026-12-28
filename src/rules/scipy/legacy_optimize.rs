use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::{Ranged, TextRange};
use std::fmt::Write;

use super::{argument_text, replacement_name};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/legacy-optimize",
    name: "legacy-optimize",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace legacy optimizers with functions that return OptimizeResult.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, member: &str) {
    let (new, method) = match member {
        "fmin" => ("minimize", "Nelder-Mead"),
        "fmin_powell" => ("minimize", "Powell"),
        "fmin_cg" => ("minimize", "CG"),
        "fmin_bfgs" => ("minimize", "BFGS"),
        "fmin_ncg" => ("minimize", "Newton-CG"),
        "fmin_l_bfgs_b" => ("minimize", "L-BFGS-B"),
        "fmin_tnc" => ("minimize", "TNC"),
        "fmin_cobyla" => ("minimize", "COBYLA"),
        "fmin_slsqp" => ("minimize", "SLSQP"),
        "fminbound" => ("minimize_scalar", "bounded"),
        "brent" | "golden" => ("minimize_scalar", member),
        "leastsq" => ("least_squares", ""),
        "fsolve" => ("root", ""),
        "newton_krylov" => ("root", "krylov"),
        "broyden1" | "broyden2" | "anderson" | "excitingmixing" | "linearmixing"
        | "diagbroyden" => ("root", member),
        _ => return,
    };
    let recommendation = match (new, method) {
        (_, "") => format!("{new}(fun, x0)"),
        ("minimize_scalar", "bounded") => {
            "minimize_scalar(fun, bounds=(a, b), method='bounded')".into()
        }
        ("minimize_scalar", _) => format!("minimize_scalar(fun, method='{method}')"),
        _ => format!("{new}(fun, x0, method='{method}')"),
    };
    let fix = rewrite(checker, call, member, new, method);
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        format!(
            "SciPy lists optimize.{member} as legacy. Use optimize.{recommendation}, \
                 which returns an OptimizeResult."
        ),
        fix,
    );
}

// These functions normally return tuples. Only rewrite an explicit selection of the solution.
fn solution_range(checker: &Checker<'_>, call: &ExprCall, member: &str) -> Option<TextRange> {
    if !matches!(member, "leastsq" | "fmin_l_bfgs_b" | "fmin_tnc") {
        return Some(call.range());
    }
    let Expr::Subscript(sub) = checker.semantic().current_expression_parent()? else {
        return None;
    };
    (sub.value.range() == call.range()
        && checker.slice(&*sub.slice) == "0"
        && !super::has_comment(checker, sub))
    .then_some(sub.range())
}

fn rewrite(
    checker: &Checker<'_>,
    call: &ExprCall,
    member: &str,
    new: &str,
    method: &str,
) -> Option<Fix> {
    if !super::rewriteable_call(checker, call) || member == "fmin_cobyla" {
        return None;
    }
    let span = solution_range(checker, call, member)?;
    let (func, import) = replacement_name(checker, call, "scipy.optimize", new)?;
    let args = &call.arguments;
    let text = |expr: &Expr| argument_text(checker, call, expr);
    let mut out = match (member, &*args.args) {
        ("fminbound", [f, low, high]) => {
            format!("{func}({}, bounds=({}, {})", text(f), text(low), text(high))
        }
        ("brent" | "golden", [f]) => format!("{func}({}", text(f)),
        ("brent" | "golden" | "fminbound", _) => return None,
        ("fmin_ncg", [f, x, grad]) if args.find_keyword("fprime").is_none() => {
            format!("{func}({}, {}, jac={}", text(f), text(x), text(grad))
        }
        (_, [f, x]) => format!("{func}({}, {}", text(f), text(x)),
        _ => return None,
    };
    for kw in &args.keywords {
        match (member, kw.arg.as_deref()?) {
            (_, "disp" | "full_output" | "retall") if matches!(&kw.value,Expr::BooleanLiteral(b) if !b.value) =>
                {}
            (_, "args") if new != "root" || member == "fsolve" => {
                write!(out, ", {}", checker.slice(kw)).ok()?;
            }
            (
                "fmin_cg" | "fmin_bfgs" | "fmin_ncg" | "fmin_l_bfgs_b" | "fmin_tnc" | "fmin_slsqp"
                | "fsolve",
                "fprime",
            )
            | ("leastsq", "Dfun") => {
                write!(out, ", jac={}", super::keyword_value(checker, kw)).ok()?;
            }
            ("fmin_l_bfgs_b" | "fmin_tnc", "approx_grad")
                if matches!(&kw.value,Expr::BooleanLiteral(b) if b.value)
                    && args.find_keyword("fprime").is_none() => {}
            ("fmin_l_bfgs_b" | "fmin_tnc" | "fmin_slsqp", "bounds") => {
                write!(out, ", {}", checker.slice(kw)).ok()?;
            }
            ("brent" | "golden", "brack") => {
                write!(out, ", bracket={}", super::keyword_value(checker, kw)).ok()?;
            }
            _ => return None,
        }
    }
    if matches!(member, "fmin_l_bfgs_b" | "fmin_tnc")
        && args.find_keyword("fprime").is_none()
        && args.find_keyword("approx_grad").is_none()
    {
        out.push_str(", jac=True");
    }
    if !method.is_empty() {
        write!(out, ", method=\"{method}\"").ok()?;
    }
    out.push_str(").x");
    Some(Fix::unsafe_edits(
        Edit::range_replacement(out, span),
        import,
    ))
}
