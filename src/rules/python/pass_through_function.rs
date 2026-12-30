use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    Expr, ExprCall, Parameters, Stmt, StmtFunctionDef,
    helpers::{any_over_expr, is_docstring_stmt, is_dunder, map_callable},
};
use ruff_source_file::LineRanges;
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::last_identifier;

pub static RULE: RuleMeta = RuleMeta {
    id: "python/pass-through-function",
    name: "pass-through-function",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Call the target directly when a wrapper only forwards its arguments.",
};

pub fn check(checker: &mut Checker<'_>, func: &StmtFunctionDef) {
    let method = match checker.semantic().current_statement_parent() {
        None => false,
        Some(Stmt::ClassDef(_)) if !is_dunder(&func.name) => true,
        _ => return,
    };
    if !func.decorator_list.iter().all(|d| {
        matches!(
            checker.slice(map_callable(&d.expression)),
            "deprecated" | "warnings.deprecated" | "typing_extensions.deprecated"
        )
    }) {
        return;
    }
    let Some((call, warns)) = forwarding_body(func) else {
        return;
    };
    let params = &func.parameters;
    let (msg, fix) = if method {
        let Expr::Attribute(attr) = call.func.as_ref() else {
            return;
        };
        if warns
            || attr.attr == func.name
            || !matches!(attr.value.as_ref(),Expr::Name(n) if matches!(n.id.as_str(),"self"|"cls"))
            || !forwarded(call, params, true)
        {
            return;
        }
        (
            "This method only forwards its parameters to another method on the same class. Call that method directly, and delete this one.",
            None,
        )
    } else {
        if !wrapper(call, params) {
            return;
        }
        let public = exported(checker, &func.name);
        if public && !warns && func.decorator_list.is_empty() {
            return;
        }
        let fix = if public {
            None
        } else {
            inline(checker, func, call)
        };
        (
            if warns {
                "This deprecated function emits a warning and only forwards its parameters to one call. Update callers to call the target directly, and delete this wrapper."
            } else {
                "This function only passes its parameters to one call. Call that function where this one is called, and delete this one."
            },
            fix,
        )
    };
    let range = super::definition_range(
        checker,
        func.range(),
        &func.decorator_list,
        func.name.start(),
    );
    checker.report_full(&RULE, RULE.severity, range, msg, fix);
}

fn forwarding_body(func: &StmtFunctionDef) -> Option<(&ExprCall, bool)> {
    let mut call = None;
    let mut warns = false;
    for stmt in &func.body {
        match stmt {
            Stmt::Return(r) if call.is_none() => call = Some(r.value.as_deref()?.as_call_expr()?),
            s if is_docstring_stmt(s) => {}
            Stmt::Expr(e) if call.is_none() => {
                let warning = e.value.as_call_expr()?;
                if last_identifier(&warning.func) != Some("warn")
                    || !warning
                        .arguments
                        .iter_source_order()
                        .any(|a| any_over_expr(a.value(), super::deprecation_category))
                {
                    return None;
                }
                warns = true;
            }
            _ => return None,
        }
    }
    Some((call?, warns))
}

fn forwarded(call: &ExprCall, params: &Parameters, method: bool) -> bool {
    call.arguments.iter_source_order().all(|arg| {
        let value = match arg.value() {
            Expr::Starred(s) => s.value.as_ref(),
            other => other,
        };
        let Expr::Name(n) = value else { return false };
        (!method || !matches!(n.id.as_str(), "self" | "cls")) && params.includes(&n.id)
    })
}

fn wrapper(call: &ExprCall, params: &Parameters) -> bool {
    if call.arguments.is_empty()
        || matches!(call.func.as_ref(),Expr::Attribute(a) if a.attr.as_str()=="pipe" && matches!(a.value.as_ref(),Expr::Call(c) if last_identifier(&c.func)==Some("pipe")))
    {
        return false;
    }
    forwarded(call, params, false)
        || call.arguments.keywords.is_empty()
            && matches!(call.arguments.args.as_ref(),[Expr::Call(inner)] if !inner.arguments.is_empty() && forwarded(inner,params,false))
}

fn exported(checker: &Checker<'_>, name: &str) -> bool {
    if !checker.semantic().global_scope().has("__all__") {
        return false;
    }
    checker.module_body().iter().any(|s| {
        let value = match s {
            Stmt::AugAssign(a) if matches!(a.target.as_ref(),Expr::Name(n) if n.id=="__all__") => {
                a.value.as_ref()
            }
            _ => match super::assignment(s) {
                Some(("__all__", value)) => value,
                _ => return false,
            },
        };
        any_over_expr(
            value,
            |e| matches!(e,Expr::StringLiteral(s) if s.value.to_str()==name),
        )
    })
}

// Only a one-to-one signature can be bypassed without mapping arguments
// at each call site. Methods and nested conversions need a manual rewrite.
fn identical(params: &Parameters, call: &ExprCall) -> bool {
    if !params.kwonlyargs.is_empty()
        || params.len() != call.arguments.len()
        || params
            .iter_non_variadic_params()
            .any(|p| p.default.is_some())
    {
        return false;
    }
    let mut args = call.arguments.args.iter();
    for p in params.iter_non_variadic_params() {
        if !matches!(args.next(),Some(Expr::Name(n)) if n.id==p.name().as_str()) {
            return false;
        }
    }
    if let Some(var) = &params.vararg
        && !matches!(args.next(),Some(Expr::Starred(s)) if matches!(s.value.as_ref(),Expr::Name(n) if n.id==var.name.as_str()))
    {
        return false;
    }
    match (&params.kwarg, call.arguments.keywords.as_ref()) {
        (None, []) => true,
        (Some(kw), [k]) => {
            k.arg.is_none() && matches!(&k.value,Expr::Name(n) if n.id==kw.name.as_str())
        }
        _ => false,
    }
}

fn inline(checker: &Checker<'_>, func: &StmtFunctionDef, call: &ExprCall) -> Option<Fix> {
    let target = call.func.as_name_expr()?.id.as_str();
    let name = func.name.as_str();
    let sem = checker.semantic();
    let scope = sem.global_scope();
    let id = scope.get(name)?;
    let binding = sem.binding(id);
    if name == target
        || func.is_async
        || func.parameters.includes(target)
        || !identical(&func.parameters, call)
        || scope.uses_star_imports()
        || scope.get_all(name).count() != 1
        || scope.get_all(target).count() > 1
        || sem.rebinding_scopes(id).is_some()
        || binding.references().next().is_none()
    {
        return None;
    }
    let target_id = scope.get(target);
    if target_id.is_some_and(|tid| sem.rebinding_scopes(tid).is_some()) {
        return None;
    }
    let source = checker.source();
    let lines = source.full_lines_range(func.range());
    if checker.indexer().comment_ranges().intersects(lines) {
        return None;
    }
    let mut edits = Vec::new();
    for r in binding.references() {
        let r = sem.reference(r);
        if !r.is_load()
            || lines.contains_range(r.range())
            || sem
                .lookup_symbol_in_scope(target, r.scope_id(), false)
                .binding_id()
                != target_id
        {
            return None;
        }
        if r.scope_id().is_global()
            && let Some(tid) = target_id
        {
            let target_binding = sem.binding(tid);
            if target_binding.end() > r.start()
                || !target_binding.statement(sem).is_some_and(|s| {
                    checker
                        .module_body()
                        .iter()
                        .any(|top| top.range() == s.range())
                })
            {
                return None;
            }
        }
        edits.push(Edit::range_replacement(target.to_owned(), r.range()));
    }
    let end = checker
        .module_body()
        .iter()
        .find(|s| s.start() >= lines.end())
        .map_or(lines.end(), Ranged::start);
    let delete = if checker
        .slice(TextRange::new(lines.end(), end))
        .trim()
        .is_empty()
    {
        TextRange::new(lines.start(), end)
    } else {
        lines
    };
    Some(Fix::unsafe_edits(Edit::range_deletion(delete), edits))
}
