use ruff_python_ast::helpers::is_const_true;
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_python_semantic::{BindingKind, ScopeKind};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::int_value;

use super::{
    deletion, fold_suffix, grouping_method, has_name_word, is_pandas_function,
    is_proven_pandas_receiver, lists_every_argument, method_suffix_range, qualified_in,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/sort-then-reset-index",
    name: "sort-then-reset-index",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use `ignore_index=True` instead of a separate `reset_index(drop=True)`.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if checker.is_rule_enabled(&RULE)
        && call.arguments.len() == 1
        && let Some(drop) = call.arguments.find_keyword("drop")
        && is_const_true(&drop.value)
        && !checker.semantic().global_scope().uses_star_imports()
        && let Expr::Attribute(reset) = &*call.func
        && let Expr::Call(inner) = &*reset.value
        && let Some(op) = operation(checker, inner)
    {
        let suffix = method_suffix_range(checker, call);
        let evidence = Evidence::note(drop.range(), "This discards the entire row index.");
        if op == "melt" {
            let message = "melt already resets the index by default (ignore_index=True). Drop .reset_index(drop=True).";
            let fix = suffix.and_then(|range| deletion(checker, range));
            checker.report_fact(&RULE, call.range(), message, fix, evidence);
        } else {
            let message = format!(
                "Pass ignore_index=True to {op} instead of calling .reset_index(drop=True) afterwards."
            );
            let fix =
                suffix.and_then(|range| fold_suffix(checker, inner, "ignore_index=True", range));
            checker.report_fact(&RULE, call.range(), message, fix, evidence);
        }
    }
}

fn operation<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> Option<&'a str> {
    let args = &call.arguments;
    let has = |name| args.find_keyword(name).is_some();
    if !lists_every_argument(args) || has("ignore_index") || has("inplace") {
        return None;
    }
    if let Some(axis) = args.find_keyword("axis")
        && int_value(&axis.value) != Some(0)
        && !matches!(&axis.value, Expr::StringLiteral(s) if matches!(s.value.to_str(), "index" | "rows"))
    {
        return None;
    }
    let n = args.args.len();
    if is_pandas_function(checker, &call.func, "concat") {
        args.find_argument_value("objs", 0)?;
        return (n <= 1 && !has("keys") && !has("verify_integrity")).then_some("concat");
    }
    if is_pandas_function(checker, &call.func, "melt") {
        args.find_argument_value("frame", 0)?;
        return (n <= 6).then_some("melt");
    }
    let attr = call.func.as_attribute_expr()?;
    let op = attr.attr.as_str();
    // Stop before positional axis or ignore_index. Series.explode takes ignore_index first.
    let supported = match op {
        "sort_index" | "dropna" => n == 0,
        "sort_values" if n <= 1 => {
            let empty = |e: &Expr| matches!(e, Expr::List(keys) if keys.elts.is_empty());
            let keys = args.find_argument_value("by", 0);
            !keys.is_some_and(|by| empty(by) || checker.all_assignments_match(by, empty))
        }
        "drop_duplicates" => n <= 1,
        "explode" => matches!(&*args.args, [] | [Expr::StringLiteral(_) | Expr::List(_)]),
        "sample" | "melt" => n <= 5,
        _ => false,
    };
    (supported && grouping_method(&attr.value).is_none() && frame_or_series(checker, &attr.value))
        .then_some(op)
}

/// Follow selections and frame-preserving calls, never arbitrary methods or subclasses.
fn frame_or_series<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    if let Expr::Subscript(sub) = expr {
        return frame_or_series(checker, &sub.value);
    }
    if let Expr::Attribute(attr) = expr
        && matches!(attr.attr.as_str(), "loc" | "iloc")
    {
        return frame_or_series(checker, &attr.value);
    }
    if let Some((attr, _)) = super::method_call(expr)
        && matches!(attr.attr.as_str(), "mask" | "set_index" | "copy" | "assign")
    {
        return frame_or_series(checker, &attr.value);
    }
    let Expr::Name(name) = expr else {
        return frame_source(checker, expr);
    };
    let semantic = checker.semantic();
    let conventional = has_name_word(expr, &["df", "frame", "dataframe", "series", "s"]);
    let Some(id) = semantic.resolve_name(name) else {
        return conventional;
    };
    let binding = semantic.binding(id);
    if let BindingKind::Argument = binding.kind
        && let ScopeKind::Function(f) = semantic.scopes[binding.scope].kind
        && let Some(param) = f.parameters.find(&name.id)
        && param.default.is_none()
    {
        return param.annotation().map_or(conventional, |ty| {
            is_pandas_function(checker, ty, "DataFrame")
                || is_pandas_function(checker, ty, "Series")
        });
    }
    checker.all_assignments_match(expr, |value| frame_source(checker, value))
}

fn frame_source<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    if is_proven_pandas_receiver(checker, expr) {
        return true;
    }
    let Expr::Call(call) = expr else {
        return false;
    };
    if let Some(name) = qualified_in(checker, &call.func, "linearmodels") {
        return matches!(name.segments(), ["linearmodels", "datasets", _, "load"]);
    }
    let semantic = checker.semantic();
    if let Expr::Name(name) = &*call.func
        && let Some(id) = semantic.only_binding(name)
        && let BindingKind::FunctionDefinition(scope) = semantic.binding(id).kind
        && let ScopeKind::Function(f) = semantic.scopes[scope].kind
        && f.decorator_list.is_empty()
        && let [body @ .., Stmt::Return(ret)] = f.body.as_slice()
        && body.iter().all(Stmt::is_assign_stmt)
        && let Some(value) = &ret.value
    {
        return checker.with_eval_scope(scope, || is_proven_pandas_receiver(checker, value));
    }
    false
}
