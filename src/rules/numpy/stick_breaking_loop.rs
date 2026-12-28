use super::{any_loop_statement, same, suite};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, Operator, Stmt, StmtFor, helpers::any_over_body};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/stick-breaking-loop",
    name: "stick-breaking-loop",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Compute remaining fractions using cumulative products or sums.",
};

pub fn check(checker: &mut Checker<'_>, f: &StmtFor) {
    let Expr::Call(iter) = &*f.iter else { return };
    let sem = checker.semantic();
    if !matches!(
        sem.resolve_builtin_symbol(&iter.func),
        Some("range" | "enumerate" | "zip")
    ) {
        return;
    }
    let stmt = sem.current_statement();
    let Some(siblings) = suite(checker, stmt, sem.current_statement_parent()) else {
        return;
    };
    let prior = &siblings[..siblings.partition_point(|s| s.start() < stmt.start())];
    let matches = any_loop_statement(&f.body, |s| {
        let Stmt::AugAssign(a) = s else { return false };
        if a.op != Operator::Sub {
            return false;
        }
        let remaining = &*a.target;
        prior.iter().rev().any(|init| {
            let Stmt::Assign(set) = init else {
                return false;
            };
            matches!(&*set.targets,[x] if same(x,remaining))
                && matches!(checker.slice(&*set.value), "1" | "1.0")
        }) && any_over_body(&f.body, |e| {
            let Expr::BinOp(op) = e else { return false };
            (op.op == Operator::Mult && same(&op.left, remaining))
                || (op.op == Operator::Div && same(&op.right, remaining))
        })
    });
    if matches {
        checker.report(&RULE,f.range(),"Use numpy.cumprod on the retained fractions or subtract numpy.cumsum of the pieces from one.");
    }
}
