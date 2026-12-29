use super::is_problem;
use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::edits::{ImportTarget, resolve_or_import};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::pandas::method_call;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Arguments, Expr, Stmt};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "cvxpy/mutate-problem-constraints",
    name: "mutate-problem-constraints",
    pack: Pack::Cvxpy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "CVXPY Problem.constraints returns a list copy. Construct a new Problem with the updated constraints.",
};

pub fn check<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    let targets = match stmt {
        Stmt::Expr(s) => {
            let Some((method, args)) = method_call(&s.value) else {
                return;
            };
            let name = method.attr.as_str();
            if matches!(
                name,
                "append" | "clear" | "extend" | "insert" | "pop" | "remove" | "reverse" | "sort"
            ) && let Some(problem) = problem_for_constraints(checker, &method.value)
            {
                let fix = rebuild(checker, stmt, problem, name, args);
                checker.report_fact(
                    &RULE,
                    s.value.range(),
                    RULE.summary,
                    fix,
                    Evidence::note(
                        checker.receiver_origin(problem),
                        "Receiver originates from cvxpy.Problem",
                    ),
                );
            }
            return;
        }
        Stmt::Assign(s) => s.targets.as_slice(),
        Stmt::AnnAssign(s) if s.value.is_some() => std::slice::from_ref(&*s.target),
        Stmt::AugAssign(s) => std::slice::from_ref(&*s.target),
        Stmt::Delete(s) => s.targets.as_slice(),
        _ => return,
    };
    if let Some(target) = targets.iter().find(|&target| {
        matches!(target, Expr::Subscript(sub)
        if problem_for_constraints(checker, &sub.value).is_some())
    }) {
        checker.report_fact(
            &RULE,
            stmt.range(),
            RULE.summary,
            None,
            Evidence::note(
                target.range(),
                "Subscript targets a CVXPY problem's constraints",
            ),
        );
    }
}

fn problem_for_constraints<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a Expr> {
    let attr = expr.as_attribute_expr()?;
    (attr.attr.as_str() == "constraints" && is_problem(checker, &attr.value)).then_some(&attr.value)
}

fn rebuild(
    checker: &Checker<'_>,
    stmt: &Stmt,
    problem: &Expr,
    method: &str,
    args: &Arguments,
) -> Option<Fix> {
    if !problem.is_name_expr() || checker.indexer().comment_ranges().intersects(stmt.range()) {
        return None;
    }
    let p = checker.slice(problem);
    let constraints = match (method, args.args.as_slice(), args.keywords.as_slice()) {
        ("clear", [], []) => String::new(),
        ("append" | "extend", [arg], []) if !arg.is_starred_expr() => {
            let star = if method == "extend" { "*" } else { "" };
            format!("*{p}.constraints, {star}({})", checker.slice(arg))
        }
        _ => return None,
    };
    let (ctor, import) = resolve_or_import(
        checker,
        ImportTarget::ModuleMember {
            module: "cvxpy",
            alias: "cp",
            member: "Problem",
        },
        stmt.start(),
    )?;
    let edit = Edit::range_replacement(
        format!("{p} = {ctor}({p}.objective, [{constraints}])"),
        stmt.range(),
    );
    Some(Fix::unsafe_edits(edit, import))
}
