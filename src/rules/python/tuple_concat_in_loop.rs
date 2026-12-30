use ruff_python_ast::{Expr, Operator, Stmt, StmtFor};
use ruff_python_semantic::ScopeKind;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::current_suite;

pub static RULE: RuleMeta = RuleMeta {
    id: "python/tuple-concat-in-loop",
    name: "tuple-concat-in-loop",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Build a tuple once instead of repeatedly copying its growing prefix.",
};

pub fn check(checker: &mut Checker<'_>, loop_stmt: &StmtFor) {
    let semantic = checker.semantic();
    let scope = semantic.current_scope();
    if loop_stmt.is_async
        || !matches!(scope.kind, ScopeKind::Function(_))
        || is_empty_or_singleton_sequence_literal(&loop_stmt.iter)
    {
        return;
    }
    let Some(initializer) = current_suite(checker).and_then(|suite| suite.previous_sibling())
    else {
        return;
    };
    let Some((name, Expr::Tuple(initial_value))) = super::assignment(initializer) else {
        return;
    };
    if !initial_value.elts.is_empty() {
        return;
    }
    let mut body = loop_stmt.body.iter();
    let Some(augmentation) = body
        .by_ref()
        .filter_map(Stmt::as_aug_assign_stmt)
        .find(|stmt| matches!(stmt.target.as_ref(), Expr::Name(target) if target.id == name))
    else {
        return;
    };
    if matches!(
        body.next(),
        Some(Stmt::Break(_) | Stmt::Return(_) | Stmt::Raise(_))
    ) || augmentation.op != Operator::Add
        || !augmentation
            .value
            .as_tuple_expr()
            .is_some_and(|tuple| matches!(tuple.elts.as_slice(), [item] if !item.is_starred_expr()))
        || checker.externally_rebound(semantic.scope_id, name)
    {
        return;
    }

    // Bindings are newest first. Any other write, including a second augmentation, disqualifies it.
    let binding_sites = {
        let mut bindings = scope.get_all(name);
        (bindings.next(), bindings.next(), bindings.next())
    };
    let (Some(augmented), Some(initial), None) = binding_sites else {
        return;
    };
    for (id, range) in [
        (augmented, augmentation.range()),
        (initial, initializer.range()),
    ] {
        let binding = semantic.binding(id);
        if semantic.rebinding_scopes(id).is_some()
            || binding.statement(semantic).map(Ranged::range) != Some(range)
            || binding.references().any(|id| {
                let reference = semantic.reference(id);
                reference.scope_id() != semantic.scope_id
                    || (loop_stmt.range().contains_range(reference.range())
                        && reference.range() != augmentation.target.range())
            })
        {
            return;
        }
    }
    checker.report(
        &RULE,
        augmentation.range(),
        "Repeated tuple concatenation copies the growing prefix. If only the final tuple is needed, append to a list and convert once with tuple().",
    );
}

fn is_empty_or_singleton_sequence_literal(iterable: &Expr) -> bool {
    let elements = match iterable {
        Expr::List(list) => &list.elts,
        Expr::Tuple(tuple) => &tuple.elts,
        _ => return false,
    };
    match elements.as_slice() {
        [] => true,
        [item] => !item.is_starred_expr(),
        _ => false,
    }
}
