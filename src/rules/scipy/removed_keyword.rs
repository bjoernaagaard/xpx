use super::plain_string;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Arguments, Expr, ExprCall, Keyword, Number, UnaryOp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/removed-keyword",
    name: "removed-keyword",
    pack: Pack::Scipy,
    severity: Severity::Error,
    fix_safety: FixSafety::Mixed,
    summary: "Replace keywords and argument values removed from SciPy.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let args = &call.arguments;
    if args.keywords.is_empty()
        && args.args.len() < 4
        && !args.args.iter().any(Expr::is_string_literal_expr)
    {
        return;
    }
    if let Expr::Attribute(attr) = &*call.func
        && matches!(
            attr.attr.as_str(),
            "query"
                | "query_ball_point"
                | "query_ball_tree"
                | "query_pairs"
                | "count_neighbors"
                | "sparse_distance_matrix"
        )
        && let Some(kw) = args.find_keyword("n_jobs")
    {
        tree_query(checker, args, &attr.value, attr.attr.as_str(), kw);
        return;
    }
    let Some(name) = checker.semantic().resolve_qualified_name(&call.func) else {
        return;
    };
    if name.segments().first() != Some(&"scipy")
        || !checker.resolves_unambiguously_to_module(&call.func, "scipy")
    {
        return;
    }
    match name.segments() {
        [
            "scipy",
            "sparse",
            "linalg",
            solver @ ("bicg" | "bicgstab" | "cg" | "cgs" | "gmres" | "lgmres" | "gcrotmk"
            | "minres" | "qmr" | "tfqmr"),
        ] => {
            iterative_solver(checker, call, solver);
        }
        ["scipy", "spatial", "distance", func @ ("cdist" | "pdist")] => {
            if args.args.iter().any(|arg| plain_string(arg, "wminkowski"))
                || args
                    .find_keyword("metric")
                    .is_some_and(|kw| plain_string(&kw.value, "wminkowski"))
            {
                checker.report(
                    &RULE,
                    call.range(),
                    format!(
                        "{func} no longer knows the metric 'wminkowski' and raises ValueError. \
                         Write 'minkowski' with w=, which weights each term as the sum of w times \
                         |u - v| to the power p, so check that the weights still mean what the old \
                         code meant."
                    ),
                );
            }
        }
        ["scipy", module, func] => {
            for kw in &args.keywords {
                check_keyword(checker, args, module, func, kw);
            }
        }
        _ => {}
    }
}

fn iterative_solver(checker: &mut Checker<'_>, call: &ExprCall, solver: &str) {
    let args = &call.arguments;
    if args.args.len() >= 4 && !args.args.iter().any(Expr::is_starred_expr) {
        checker.report(
            &RULE,
            call.range(),
            format!(
                "{solver} takes only A, b and x0 by position, and a fourth positional \
                 argument raises TypeError. Pass rtol= and the other options by keyword."
            ),
        );
    }
    if let Some(kw) = args.find_keyword("tol") {
        let fix = if keyword_available(args, "rtol") {
            rename(kw, "rtol").map(Fix::safe_edit)
        } else {
            None
        };
        let message = if solver == "minres" {
            "minres rejects tol= with TypeError. Specify the relative tolerance with rtol=; \
             minres has no absolute tolerance parameter."
                .to_owned()
        } else {
            format!(
                "{solver} no longer takes tol= and raises TypeError. Write rtol=, the \
                 relative tolerance, and set atol= if the old code relied on an absolute \
                 one."
            )
        };
        checker.report_full(&RULE, RULE.severity, kw.range(), message, fix);
    }
    if let Some(kw) = args.find_keyword("atol")
        && plain_string(&kw.value, "legacy")
    {
        let message = if solver == "minres" {
            "minres does not accept atol= and raises TypeError. Remove atol=; rtol= \
             specifies relative tolerance only."
                .to_owned()
        } else {
            format!(
                "{solver} rejects atol='legacy' and raises ValueError. Write a number for \
                 atol, such as 0.0, the default."
            )
        };
        checker.report(&RULE, kw.range(), message);
    }
    if solver == "gmres"
        && let Some(kw) = args.find_keyword("restrt")
    {
        let fix = rename_or_drop(checker, args, kw, "restart");
        checker.report_full(
            &RULE,
            RULE.severity,
            kw.range(),
            "gmres no longer takes restrt= and raises TypeError. Write restart=.",
            fix,
        );
    }
}

fn check_keyword(
    checker: &mut Checker<'_>,
    args: &Arguments,
    module: &str,
    func: &str,
    kw: &Keyword,
) {
    let Some(key) = kw.arg.as_deref() else { return };
    // Use the first documented deprecation, even when removal came later.
    let (_, message, fix) = match (module, func, key) {
        ("linalg", "solve", "sym_pos") if matches!(&kw.value, Expr::BooleanLiteral(b) if b.value) =>
        {
            let fix = if checker.can_insert_quoted_string()
                && positional_slot_free(args, "assume_a", 7)
            {
                rename(kw, "assume_a").map(|edit| {
                    let value = Edit::range_replacement("'pos'".into(), kw.value.range());
                    Fix::safe_edits(edit, [value])
                })
            } else {
                None
            };
            (
                "0.19",
                "solve no longer takes sym_pos= and raises TypeError. Write assume_a='pos' \
                 for a symmetric positive definite matrix."
                    .to_owned(),
                fix,
            )
        }
        ("linalg", "solve", "sym_pos") => (
            "0.19",
            "solve no longer takes sym_pos= and raises TypeError. Delete it, or write \
             assume_a='pos' where the matrix is positive definite."
                .to_owned(),
            None,
        ),
        ("linalg", "eigh" | "eigvalsh", "eigvals") => {
            let fix = rename_or_drop(checker, args, kw, "subset_by_index");
            (
                "1.5",
                format!(
                    "{func} no longer takes eigvals= and raises TypeError. Write \
                     subset_by_index= with the same pair of indices."
                ),
                fix,
            )
        }
        ("linalg", "eigh" | "eigvalsh", "turbo") => (
            "1.5",
            format!(
                "{func} no longer takes turbo= and raises TypeError. Delete it, or choose a \
                 LAPACK routine with driver=, such as driver='gvd' for a generalized \
                 problem."
            ),
            None,
        ),
        ("linalg", "pinv" | "pinvh", "cond" | "rcond") => (
            "1.7",
            format!(
                "{func} no longer takes cond= or rcond= and raises TypeError. Write atol= \
                 for an absolute cutoff or rtol= for one relative to the largest singular \
                 value."
            ),
            None,
        ),
        ("integrate", "simpson", "even") => {
            let fix = remove(checker, args, kw).map(Fix::unsafe_edit);
            (
                "1.11",
                "simpson no longer takes even= and raises TypeError. Delete it.".to_owned(),
                fix,
            )
        }
        ("integrate", "cumulative_trapezoid", "initial") if removed_initial(checker, &kw.value) => {
            (
                "1.12",
                "cumulative_trapezoid raises ValueError for an initial other than 0 or \
             None. Write initial=0, and add the start value to the result if it is an \
             offset."
                    .to_owned(),
                None,
            )
        }
        ("stats", "kendalltau", "initial_lexsort") => {
            let fix = drop_unused(checker, args, kw);
            (
                "1.10",
                "kendalltau no longer takes initial_lexsort= and raises TypeError. Delete it."
                    .to_owned(),
                fix,
            )
        }
        ("stats", "iqr" | "median_abs_deviation", "scale") if plain_string(&kw.value, "raw") => {
            let edit = Edit::range_replacement("1.0".into(), kw.value.range());
            let fix = if func == "iqr" {
                Fix::safe_edit(edit)
            } else {
                Fix::unsafe_edit(edit)
            };
            (
                "1.5",
                format!(
                    "{func} rejects scale='raw' and raises ValueError. Write scale=1.0, the \
                     default, which leaves the result unscaled."
                ),
                Some(fix),
            )
        }
        ("optimize", "fmin_l_bfgs_b", "iprint" | "disp") => {
            let fix = drop_unused(checker, args, kw);
            (
                "1.15",
                "fmin_l_bfgs_b no longer takes iprint= or disp= and raises TypeError. \
                 Delete it, and read the result's message instead of printed output."
                    .to_owned(),
                fix,
            )
        }
        _ => return,
    };
    checker.report_full(&RULE, RULE.severity, kw.range(), message, fix);
}

fn tree_query<'a>(
    checker: &mut Checker<'a>,
    args: &Arguments,
    receiver: &'a Expr,
    method: &str,
    kw: &Keyword,
) {
    let from_tree = |class: &str| {
        let constructor = |expr: &Expr| {
            let Expr::Call(call) = expr else { return false };
            checker
                .semantic()
                .matches_qualified_name(&call.func, &["scipy", "spatial", class])
                && checker.resolves_unambiguously_to_module(&call.func, "scipy")
        };
        constructor(receiver) || checker.all_assignments_match(receiver, constructor)
    };
    let is_ckdtree = from_tree("cKDTree");
    if !is_ckdtree && !from_tree("KDTree") {
        return;
    }
    let supports_workers = matches!(method, "query" | "query_ball_point");
    if supports_workers
        && positional_slot_free(args, "workers", 5)
        && let Some(edit) = rename(kw, "workers")
    {
        let fix = if is_ckdtree {
            Fix::safe_edit(edit)
        } else {
            Fix::unsafe_edit(edit)
        };
        checker.report_with_fix(
            &RULE,
            kw.range(),
            format!(
                "{method} no longer takes n_jobs= and raises TypeError. SciPy renamed it \
                 workers=."
            ),
            fix,
        );
    } else {
        checker.report(
            &RULE,
            kw.range(),
            format!(
                "{method} no longer takes n_jobs= and raises TypeError. Delete it, or pass \
                 workers= where the method takes it."
            ),
        );
    }
}

fn keyword_available(args: &Arguments, name: &str) -> bool {
    args.find_keyword(name).is_none() && !args.keywords.iter().any(|kw| kw.arg.is_none())
}

fn positional_slot_free(args: &Arguments, name: &str, one_based_position: usize) -> bool {
    args.args.len() < one_based_position
        && !args.args.iter().any(Expr::is_starred_expr)
        && keyword_available(args, name)
}

fn rename(kw: &Keyword, new: &str) -> Option<Edit> {
    Some(Edit::range_replacement(
        new.into(),
        kw.arg.as_ref()?.range(),
    ))
}

fn remove(checker: &Checker<'_>, args: &Arguments, kw: &Keyword) -> Option<Edit> {
    remove_keyword_argument(args, kw, checker.tokens(), checker.source())
}

// Only restrt and eigvals have a declarative deletion when the new name may already be supplied.
fn rename_or_drop(checker: &Checker<'_>, args: &Arguments, kw: &Keyword, new: &str) -> Option<Fix> {
    if keyword_available(args, new) {
        rename(kw, new).map(Fix::safe_edit)
    } else {
        remove(checker, args, kw).map(Fix::unsafe_edit)
    }
}

fn drop_unused(checker: &Checker<'_>, args: &Arguments, kw: &Keyword) -> Option<Fix> {
    let edit = remove(checker, args, kw)?;
    // Dropping an ignored option must not silently discard a call or other side effect.
    if kw.value.is_literal_expr()
        || kw.value.is_name_expr()
        || matches!(&kw.value, Expr::UnaryOp(op)
            if matches!(op.op, UnaryOp::UAdd | UnaryOp::USub) && op.operand.is_number_literal_expr())
    {
        Some(Fix::safe_edit(edit))
    } else {
        Some(Fix::unsafe_edit(edit))
    }
}

fn removed_initial(checker: &Checker<'_>, expr: &Expr) -> bool {
    let value = match expr {
        Expr::UnaryOp(op) if matches!(op.op, UnaryOp::UAdd | UnaryOp::USub) => &*op.operand,
        _ => expr,
    };
    let Expr::NumberLiteral(number) = value else {
        return false;
    };
    // The spec excludes decimal zero spellings only. A radix prefix or a nonzero
    // significand that underflows to zero still matches.
    match number.value {
        Number::Int(_) => !checker
            .slice(number)
            .bytes()
            .all(|b| matches!(b, b'0' | b'_')),
        Number::Float(_) => checker
            .slice(number)
            .bytes()
            .take_while(|b| !matches!(b, b'e' | b'E'))
            .any(|b| matches!(b, b'1'..=b'9')),
        Number::Complex { .. } => false,
    }
}
