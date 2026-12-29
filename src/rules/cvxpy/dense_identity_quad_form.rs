use super::{dimension, local_leaf};
use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::edits::{ImportTarget, resolve_or_import};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "cvxpy/dense-identity-quad-form",
    name: "dense-identity-quad-form",
    pack: Pack::Cvxpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Use cvxpy.sum_squares(x) to avoid allocating a dense identity in quad_form.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let [vector, Expr::Call(identity)] = call.arguments.args.as_slice() else {
        return;
    };
    let Some(path) = checker.semantic().resolve_qualified_name(&call.func) else {
        return;
    };
    if !matches!(
        path.segments(),
        ["cvxpy", "quad_form"]
            | ["cvxpy", "atoms", "quad_form"]
            | ["cvxpy", "atoms", "quad_form", "quad_form"]
    ) || !checker.resolves_unambiguously_to_module(&call.func, "cvxpy")
        || !checker.resolves_unambiguously_to_module(&identity.func, "numpy")
        || super::ambiguous_class_binding(checker, &call.func)
        || super::ambiguous_class_binding(checker, &identity.func)
        || !checker
            .semantic()
            .resolve_qualified_name(&identity.func)
            .is_some_and(|q| matches!(q.segments(), ["numpy", "eye" | "identity"]))
    {
        return;
    }
    let Some(("Variable", variable)) = local_leaf(checker, vector) else {
        return;
    };
    let ([length], [], [size], []) = (
        variable.arguments.args.as_slice(),
        variable.arguments.keywords.as_slice(),
        identity.arguments.args.as_slice(),
        identity.arguments.keywords.as_slice(),
    ) else {
        return;
    };
    let Some(n) = dimension(length) else { return };
    if dimension(size) != Some(n) {
        return;
    }
    let fix = replacement(checker, call, vector, path.segments().len() == 4);
    checker.report_fact(
        &RULE,
        call.range(),
        RULE.summary,
        fix,
        Evidence::note(
            identity.range(),
            "NumPy identity matrix matches the CVXPY variable length",
        ),
    );
}

fn replacement(
    checker: &Checker<'_>,
    call: &ExprCall,
    vector: &Expr,
    submodule: bool,
) -> Option<Fix> {
    if checker
        .indexer()
        .comment_ranges()
        .intersects(call.arguments.range())
    {
        return None;
    }
    let args = Edit::range_replacement(
        format!("({})", checker.slice(vector)),
        call.arguments.range(),
    );
    if let Expr::Attribute(attr) = &*call.func
        && !submodule
    {
        let rename = Edit::range_replacement("sum_squares".into(), attr.attr.range());
        return Some(Fix::safe_edits(rename, [args]));
    }
    if checker
        .indexer()
        .comment_ranges()
        .intersects(call.func.range())
    {
        return None;
    }
    let (name, import) = resolve_or_import(
        checker,
        ImportTarget::ModuleMember {
            module: "cvxpy",
            alias: "cp",
            member: "sum_squares",
        },
        call.start(),
    )?;
    let rename = Edit::range_replacement(name.into_owned(), call.func.range());
    Some(Fix::unsafe_edits(rename, [args].into_iter().chain(import)))
}
