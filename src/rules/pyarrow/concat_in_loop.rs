use ruff_python_ast::{Expr, Stmt, StmtFor};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::resolves_to_pyarrow;

pub static RULE: RuleMeta = RuleMeta {
    id: "pyarrow/concat-in-loop",
    name: "concat-in-loop",
    pack: Pack::PyArrow,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Collect Arrow tables or arrays and concatenate once instead of growing an accumulator in a loop.",
};

const MESSAGE: &str = "Repeated concatenation rebuilds earlier chunks or copies earlier values. If only the final result is needed, collect the parts and concatenate once, keeping the seed first.";

pub fn check(checker: &mut Checker<'_>, stmt_for: &StmtFor) {
    if stmt_for.is_async || !stmt_for.orelse.is_empty() {
        return;
    }
    let Expr::Name(loop_target) = stmt_for.target.as_ref() else {
        return;
    };
    let [Stmt::Assign(assign)] = stmt_for.body.as_slice() else {
        return;
    };
    let [Expr::Name(accum)] = assign.targets.as_slice() else {
        return;
    };
    if accum.id == loop_target.id {
        return;
    }
    let Expr::Call(call) = assign.value.as_ref() else {
        return;
    };
    if !call.arguments.keywords.is_empty() {
        return;
    }
    let [arg] = call.arguments.args.as_ref() else {
        return;
    };
    let elts = match arg {
        Expr::List(list) => list.elts.as_slice(),
        Expr::Tuple(tuple) => tuple.elts.as_slice(),
        _ => return,
    };
    let [Expr::Name(first), Expr::Name(second)] = elts else {
        return;
    };
    if first.id != accum.id || second.id != loop_target.id {
        return;
    }
    let Some(qname) = checker.semantic().resolve_qualified_name(&call.func) else {
        return;
    };
    if !matches!(
        qname.segments(),
        ["pyarrow", "concat_tables" | "concat_arrays"]
    ) || !resolves_to_pyarrow(checker, &call.func)
    {
        return;
    }
    checker.report(&RULE, call.range(), MESSAGE);
}
