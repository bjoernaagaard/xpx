use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::{TokenKind, parenthesized_range};
use ruff_python_ast::{Expr, ExprCall, ExprDict};
use ruff_text_size::Ranged;
use ruff_text_size::{TextRange, TextSize};

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/minimize-unknown-option",
    name: "minimize-unknown-option",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Remove options unsupported by the selected minimize method.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, method: &str) {
    let Some(options) = call.arguments.find_keyword("options") else {
        return;
    };
    let solver = match method {
        "dogleg" | "trust-ncg" | "trust-krylov" | "trust-exact" => "trust-region",
        "nelder-mead" | "powell" | "cg" | "bfgs" | "newton-cg" | "l-bfgs-b" | "tnc" | "cobyla"
        | "cobyqa" | "slsqp" | "trust-constr" => method,
        _ => return,
    };
    match &options.value {
        Expr::Dict(dict) => {
            for (index, item) in dict.items.iter().enumerate() {
                let Some(key) = &item.key else { continue };
                let name = match key {
                    Expr::StringLiteral(s) if super::plain_string(key, s.value.to_str()) => {
                        s.value.to_str()
                    }
                    Expr::Name(name) => name.id.as_str(),
                    _ => continue,
                };
                if unsupported(solver, name) {
                    let edit = remove_item(checker, dict, index);
                    report(checker, method, name, item.range(), edit);
                }
            }
        }
        Expr::Call(dict) if checker.semantic().match_builtin_expr(&dict.func, "dict") => {
            for kw in &dict.arguments.keywords {
                if let Some(name) = kw.arg.as_deref()
                    && unsupported(solver, name)
                {
                    let edit = remove_keyword_argument(
                        &dict.arguments,
                        kw,
                        checker.tokens(),
                        checker.source(),
                    );
                    report(checker, method, name, kw.range(), edit);
                }
            }
        }
        _ => {}
    }
}

fn report(
    checker: &mut Checker<'_>,
    method: &str,
    name: &str,
    span: TextRange,
    edit: Option<Edit>,
) {
    let (severity, effect) = if method == "trust-constr" {
        (Severity::Error, "raises TypeError for")
    } else {
        (Severity::Warning, "warns and ignores")
    };
    checker.report_full(&RULE, severity, span,
        format!("The {method} solver {effect} the option '{name}'. Check scipy.optimize.show_options for supported options."),
        edit.map(Fix::unsafe_edit));
}

fn remove_item(checker: &Checker<'_>, dict: &ExprDict, index: usize) -> Option<Edit> {
    let item = &dict.items[index];
    let tokens = checker.tokens();
    let range = |expr: &Expr| {
        parenthesized_range(expr.into(), dict.into(), tokens).unwrap_or_else(|| expr.range())
    };
    let key = range(item.key.as_ref()?);
    let span = if index > 0 {
        let gap = TextRange::new(dict.items[index - 1].end(), key.start());
        let comma = tokens
            .in_range(gap)
            .iter()
            .find(|t| t.kind() == TokenKind::Comma)?;
        TextRange::new(comma.start(), range(&item.value).end())
    } else if let Some(next) = dict.items.get(1) {
        let gap = TextRange::new(item.end(), next.start());
        let mut tail = tokens
            .in_range(gap)
            .iter()
            .skip_while(|t| t.kind() != TokenKind::Comma);
        tail.next()?;
        TextRange::new(
            key.start(),
            tail.next().map_or_else(|| next.start(), Ranged::start),
        )
    } else {
        TextRange::new(
            dict.start() + TextSize::new(1),
            dict.end() - TextSize::new(1),
        )
    };
    (!super::has_comment(checker, span)).then(|| Edit::range_deletion(span))
}

// Only compare keys covered by the solver measurements. Unrecognized spellings are outside this rule.
fn unsupported(method: &str, key: &str) -> bool {
    match key {
        "accuracy" | "maxCGit" | "mesg_num" | "minfev" | "offset" | "rescale" | "stepmx" => {
            method != "tnc"
        }
        "adaptive" | "fatol" | "initial_simplex" | "xatol" => method != "nelder-mead",
        "barrier_tol"
        | "factorization_method"
        | "initial_barrier_parameter"
        | "initial_barrier_tolerance"
        | "initial_constr_penalty"
        | "sparse_jacobian"
        | "verbose" => method != "trust-constr",
        "c1" | "c2" => !matches!(method, "cg" | "bfgs" | "newton-cg"),
        "catol" | "rhobeg" | "tol" => method != "cobyla",
        "direc" => method != "powell",
        "disp" => method == "l-bfgs-b",
        "eps" => !matches!(
            method,
            "cg" | "bfgs" | "newton-cg" | "l-bfgs-b" | "tnc" | "slsqp"
        ),
        "eta" => !matches!(method, "tnc" | "trust-region"),
        "f_target" => !matches!(method, "cobyla" | "cobyqa"),
        "feasibility_tol" | "final_tr_radius" => method != "cobyqa",
        "finite_diff_rel_step" => !matches!(
            method,
            "cg" | "bfgs" | "l-bfgs-b" | "tnc" | "slsqp" | "trust-constr"
        ),
        "ftol" => !matches!(method, "powell" | "l-bfgs-b" | "tnc" | "slsqp"),
        "gtol" => !matches!(
            method,
            "cg" | "bfgs" | "l-bfgs-b" | "tnc" | "trust-constr" | "trust-region"
        ),
        "hess_inv0" | "xrtol" => method != "bfgs",
        "inexact" => method != "trust-region",
        "initial_tr_radius" => !matches!(method, "cobyqa" | "trust-constr"),
        "iprint" => method != "slsqp",
        "maxcor" | "maxls" => method != "l-bfgs-b",
        "maxfev" => !matches!(method, "nelder-mead" | "powell" | "cobyqa"),
        "maxfun" => !matches!(method, "l-bfgs-b" | "tnc"),
        "maxiter" => method == "tnc",
        "norm" => !matches!(method, "cg" | "bfgs"),
        "return_all" => method == "trust-constr",
        "scale" => !matches!(method, "tnc" | "cobyqa"),
        "workers" => matches!(method, "nelder-mead" | "powell" | "cobyla" | "cobyqa"),
        "xtol" => !matches!(method, "powell" | "newton-cg" | "tnc" | "trust-constr"),
        _ => false,
    }
}
