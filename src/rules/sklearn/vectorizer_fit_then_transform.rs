use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::traversal::EnclosingSuite;
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, Stmt};
use ruff_python_semantic::analyze::typing::find_binding_value;
use ruff_python_semantic::{BindingId, BindingKind, SemanticModel};
use ruff_text_size::{Ranged, TextRange};

use super::{following, has_call, same, single_arg};
use crate::checker::{Checker, expr_head_name};
use crate::edits::{is_scalar_literal, range_in_parent};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{
    current_suite, is_repeatable_receiver, is_unshadowed_builtin, previous_siblings,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/vectorizer-fit-then-transform",
    name: "vectorizer-fit-then-transform",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Build the document matrix once with fit_transform.",
};

const TEXT_MSG: &str = "fit already builds the document matrix. Use fit_transform to avoid processing the same documents twice.";
const DICT_MSG: &str = "DictVectorizer reads these records twice. When the records are unchanged and replayable, use fit_transform to fit and build the matrix in one pass.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum VectorizerKind {
    Text,
    Dict,
}

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, method: &'a ExprAttribute) {
    let Some(docs) = single_arg(call) else { return };
    if docs.is_starred_expr() {
        return;
    }
    if method.attr.as_str() == "fit" {
        if !matches!(checker.semantic().current_statement(), Stmt::Expr(e) if e.value.range() == call.range())
            || !method.value.is_name_expr()
        {
            return;
        }
        let Some(kind) = vectorizer_kind(checker, &method.value) else {
            return;
        };
        let matched = match kind {
            VectorizerKind::Text => has_call(following(checker), |later| {
                is_matching_transform(later, &method.value, docs)
            }),
            VectorizerKind::Dict => {
                is_repeatable_records(docs)
                    && has_straight_line_transform(checker, &method.value, docs)
            }
        };
        if matched {
            let msg = if kind == VectorizerKind::Text {
                TEXT_MSG
            } else {
                DICT_MSG
            };
            checker.report(&RULE, call.range(), msg);
        }
        return;
    }
    let Expr::Call(fit) = &*method.value else {
        return;
    };
    let Expr::Attribute(m) = &*fit.func else {
        return;
    };
    if m.attr.as_str() != "fit" || !single_arg(fit).is_some_and(|x| same(x, docs)) {
        return;
    }
    let Some(kind) = vectorizer_kind(checker, &m.value) else {
        return;
    };
    if kind == VectorizerKind::Dict && !is_repeatable_records(docs) {
        return;
    }
    let (msg, fix) = if kind == VectorizerKind::Text {
        let receiver = range_in_parent(checker, &m.value, m.into());
        let suffix = TextRange::new(receiver.end(), fit.end());
        let fix = (!checker.indexer().comment_ranges().intersects(suffix)).then(|| {
            Fix::unsafe_edits(
                Edit::range_deletion(suffix),
                [Edit::range_replacement(
                    "fit_transform".into(),
                    method.attr.range(),
                )],
            )
        });
        (TEXT_MSG, fix)
    } else {
        (DICT_MSG, None)
    };
    checker.report_full(&RULE, RULE.severity, call.range(), msg, fix);
}

fn is_matching_transform(later: &ExprCall, receiver: &Expr, docs: &Expr) -> bool {
    matches!(&*later.func, Expr::Attribute(m) if m.attr.as_str() == "transform" && same(&m.value, receiver))
        && single_arg(later).is_some_and(|x| same(docs, x))
}

fn is_repeatable_records(expr: &Expr) -> bool {
    is_repeatable_receiver(expr)
        || is_scalar_literal(expr)
        || match expr {
            Expr::List(list) => list.elts.iter().all(is_repeatable_records),
            Expr::Dict(dict) => dict.items.iter().all(|item| {
                item.key.as_ref().is_some_and(is_repeatable_records)
                    && is_repeatable_records(&item.value)
            }),
            _ => false,
        }
}

fn shadowed_by_type_param(checker: &Checker<'_>, expr: &Expr) -> bool {
    expr_head_name(expr).is_some_and(|h| {
        checker
            .is_shadowed_by_active_type_param(h.id.as_str(), checker.eager_head_binding_scope(expr))
    })
}

fn vectorizer_kind(checker: &Checker<'_>, expr: &Expr) -> Option<VectorizerKind> {
    let Expr::Name(name) = expr else {
        return ctor_kind(checker, expr);
    };
    if shadowed_by_type_param(checker, expr) {
        return None;
    }
    let semantic = checker.semantic();
    let id = semantic.resolve_name(name)?;
    let binding = semantic.binding(id);
    if !matches!(binding.kind, BindingKind::Assignment)
        || checker.externally_rebound(binding.scope, &name.id)
        || semantic.rebinding_scopes(id).is_some()
        || checker.eager_head_binding_scope(expr) != Some(binding.scope)
    {
        return None;
    }
    let value = find_binding_value(binding, semantic)?;
    let kind = checker.with_eval_scope(binding.scope, || ctor_kind(checker, value))?;
    if kind == VectorizerKind::Text {
        // Preserve the all-assignments proof for the text vectorizers' unsafe edit.
        return checker
            .all_assignments_match(expr, |rhs| ctor_kind(checker, rhs) == Some(kind))
            .then_some(kind);
    }
    // Rechecking every assignment at every fit is quadratic. For a reused name,
    // require the resolved constructor to precede the fit in this very suite;
    // a conditional assignment in a different branch cannot establish its type.
    if semantic.scopes[binding.scope]
        .get_all(&name.id)
        .nth(1)
        .is_some()
    {
        let suite = current_suite(checker)?;
        EnclosingSuite::new(
            previous_siblings(&suite),
            binding.statement(semantic)?.into(),
        )?;
    }
    Some(kind)
}

fn ctor_kind(checker: &Checker<'_>, value: &Expr) -> Option<VectorizerKind> {
    let Expr::Call(ctor) = value else { return None };
    if shadowed_by_type_param(checker, &ctor.func) {
        return None;
    }
    let kind = match checker
        .semantic()
        .resolve_qualified_name(&ctor.func)?
        .segments()
    {
        [
            "sklearn",
            "feature_extraction",
            "text",
            "CountVectorizer" | "TfidfVectorizer",
        ] => VectorizerKind::Text,
        ["sklearn", "feature_extraction", "DictVectorizer"] => VectorizerKind::Dict,
        _ => return None,
    };
    checker
        .resolves_unambiguously_to_module(&ctor.func, "sklearn")
        .then_some(kind)
}

fn has_straight_line_transform(checker: &Checker<'_>, receiver: &Expr, docs: &Expr) -> bool {
    let semantic = checker.semantic();
    let Some(recv_binding) = receiver
        .as_name_expr()
        .and_then(|n| semantic.resolve_name(n))
    else {
        return false;
    };
    if semantic.binding(recv_binding).references.len() < 2 {
        return false;
    }
    for stmt in following(checker) {
        let value = match stmt {
            Stmt::Expr(s) => Some(&*s.value),
            Stmt::Assign(s) => Some(&*s.value),
            Stmt::Return(s) => s.value.as_deref(),
            Stmt::AnnAssign(s) => s.value.as_deref(),
            _ => None,
        };
        if value.is_some_and(|v| has_direct_transform(checker, v, recv_binding, receiver, docs)) {
            return true;
        }
        if !is_safe_intervening_stmt(checker, stmt, receiver, docs) {
            return false;
        }
    }
    false
}

fn has_direct_transform(
    checker: &Checker<'_>,
    expr: &Expr,
    recv_binding: BindingId,
    receiver: &Expr,
    docs: &Expr,
) -> bool {
    if any_over_expr(expr, is_deferred) {
        return false;
    }
    let semantic = checker.semantic();
    let mut transform_start = None;
    any_over_expr(expr, |e| {
        if let Expr::Call(c) = e
            && is_matching_transform(c, receiver, docs)
            && matches!(&*c.func, Expr::Attribute(m)
                if m.value.as_name_expr().and_then(|n| semantic.resolve_name(n)) == Some(recv_binding))
            && single_arg(c).is_some_and(|x| same_bindings(semantic, docs, x))
        {
            transform_start = Some(c.start());
            return true;
        }
        false
    });
    let Some(start) = transform_start else {
        return false;
    };
    !any_over_expr(
        expr,
        |e| matches!(e, Expr::Call(c) if c.end() < start && !is_safe_read_call(checker, c, receiver)),
    )
}

fn is_deferred(e: &Expr) -> bool {
    matches!(
        e,
        Expr::Lambda(_) | Expr::Generator(_) | Expr::If(_) | Expr::BoolOp(_)
    ) || matches!(e, Expr::ListComp(_) | Expr::SetComp(_) | Expr::DictComp(_))
        || matches!(
            e,
            Expr::Named(_) | Expr::Yield(_) | Expr::YieldFrom(_) | Expr::Await(_)
        )
}

fn same_bindings(semantic: &SemanticModel<'_>, a: &Expr, b: &Expr) -> bool {
    if let (Expr::Name(x), Expr::Name(y)) = (a, b) {
        return semantic.resolve_name(x) == semantic.resolve_name(y);
    }
    let collect = |expr: &Expr| {
        let mut out = Vec::new();
        any_over_expr(expr, |e| {
            if let Expr::Name(n) = e {
                out.push(semantic.resolve_name(n));
            }
            false
        });
        out
    };
    collect(a) == collect(b)
}

fn is_safe_intervening_stmt(
    checker: &Checker<'_>,
    stmt: &Stmt,
    receiver: &Expr,
    docs: &Expr,
) -> bool {
    let safe = |e: &Expr| {
        !any_over_expr(e, |node| match node {
            Expr::Call(call) => !is_safe_read_call(checker, call, receiver),
            _ => is_deferred(node),
        })
    };
    match stmt {
        Stmt::Pass(_) => true,
        Stmt::Expr(s) => safe(&s.value),
        Stmt::Assign(s) => {
            safe(&s.value)
                && s.targets
                    .iter()
                    .all(|t| !target_overlaps(t, receiver, docs))
        }
        Stmt::AnnAssign(s) => {
            !target_overlaps(&s.target, receiver, docs)
                && s.value.as_deref().is_none_or(safe)
                && safe(&s.annotation)
        }
        Stmt::Assert(s) => safe(&s.test) && s.msg.as_deref().is_none_or(safe),
        _ => false,
    }
}

fn is_safe_read_call(checker: &Checker<'_>, call: &ExprCall, receiver: &Expr) -> bool {
    if let Expr::Name(name) = &*call.func {
        // Check the actual name at the call site, not a builtin an alias once imported.
        return matches!(
            name.id.as_str(),
            "print"
                | "len"
                | "dict"
                | "list"
                | "tuple"
                | "set"
                | "sorted"
                | "str"
                | "repr"
                | "type"
                | "bool"
                | "isinstance"
                | "hasattr"
        ) && is_unshadowed_builtin(checker, &name.id)
            && checker
                .semantic()
                .resolve_name(name)
                .is_some_and(|id| checker.semantic().binding(id).kind.is_builtin());
    }
    matches!(&*call.func, Expr::Attribute(a)
        if (same(&a.value, receiver)
            && matches!(a.attr.as_str(), "get_feature_names_out" | "get_params" | "get_metadata_routing"))
        || (matches!(&*a.value, Expr::Attribute(v) if same(&v.value, receiver))
            && matches!(a.attr.as_str(), "keys" | "items" | "values" | "copy" | "get")))
}

fn target_overlaps(target: &Expr, receiver: &Expr, docs: &Expr) -> bool {
    match target {
        // Only plain names and dotted paths are safe to evaluate. An index write
        // can mutate an aliased row; evaluating a target can itself consume records.
        Expr::Name(_) | Expr::Attribute(_) if expr_head_name(target).is_some() => {
            overlaps(target, receiver) || overlaps(target, docs)
        }
        Expr::Tuple(t) => t.elts.iter().any(|e| target_overlaps(e, receiver, docs)),
        Expr::List(l) => l.elts.iter().any(|e| target_overlaps(e, receiver, docs)),
        Expr::Starred(s) => target_overlaps(&s.value, receiver, docs),
        _ => true,
    }
}

fn overlaps(target: &Expr, tracked: &Expr) -> bool {
    any_over_expr(target, |part| same(part, tracked))
        || any_over_expr(tracked, |part| same(part, target))
}
