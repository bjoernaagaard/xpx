use ruff_python_ast::{ExceptHandler, Expr, ExprCall, ExprName, Stmt};
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::FxHashSet;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::optuna_integration::{has_keyword_unpacking, integration_member};

pub static RULE: RuleMeta = RuleMeta {
    id: "optuna_integration/optuna-search-cv-missing-groups",
    name: "optuna-search-cv-missing-groups",
    pack: Pack::OptunaIntegration,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Require groups= on OptunaSearchCV.fit() when using a group-aware CV splitter.",
};

const MESSAGE: &str = "OptunaSearchCV.fit omits the group labels its CV splitter needs. Pass groups= with the group of each row.";

const GROUP_SPLITTERS: &[&str] = &[
    "GroupKFold",
    "GroupShuffleSplit",
    "LeaveOneGroupOut",
    "LeavePGroupsOut",
    "StratifiedGroupKFold",
];

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, receiver: &'a Expr) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    if !fit_omits_groups(call) {
        return;
    }

    let needs_groups = match receiver {
        Expr::Call(ctor) => {
            integration_member(checker, &ctor.func) == Some("OptunaSearchCV")
                && cv_arg(ctor)
                    .is_some_and(|cv| is_group_splitter_expr(checker, cv, &FxHashSet::default()))
        }
        Expr::Name(name) => receiver_has_group_cv(checker, name),
        _ => false,
    };

    if needs_groups {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}

fn fit_omits_groups(call: &ExprCall) -> bool {
    if let Some(kw) = call.arguments.find_keyword("groups") {
        return matches!(kw.value, Expr::NoneLiteral(_));
    }
    if has_keyword_unpacking(&call.arguments)
        || call.arguments.args.iter().any(Expr::is_starred_expr)
    {
        return false;
    }
    match call.arguments.args.get(2) {
        Some(expr) => matches!(expr, Expr::NoneLiteral(_)),
        None => true,
    }
}

fn cv_arg(call: &ExprCall) -> Option<&Expr> {
    call.arguments
        .find_keyword("cv")
        .map(|kw| &kw.value)
        .or_else(|| {
            if call
                .arguments
                .args
                .iter()
                .take(3)
                .any(Expr::is_starred_expr)
            {
                None
            } else {
                call.arguments.args.get(2)
            }
        })
}

fn receiver_has_group_cv<'a>(checker: &Checker<'a>, receiver: &ExprName) -> bool {
    let receiver_name = receiver.id.as_str();
    let mut group_vars: FxHashSet<&'a str> = FxHashSet::default();
    let mut receiver_cv_is_group: Option<(bool, TextRange)> = None;

    for stmt in preceding_statements_in_scope(checker) {
        if let Some((target, target_range, value)) = single_name_assignment(stmt) {
            if target == receiver_name {
                if let Some(set_params) = receiver_set_params_call(value, receiver_name) {
                    apply_set_params(
                        checker,
                        set_params,
                        &group_vars,
                        &mut receiver_cv_is_group,
                        Some(target_range),
                    );
                } else if let Expr::Call(ctor) = value
                    && integration_member(checker, &ctor.func) == Some("OptunaSearchCV")
                {
                    let is_group = cv_arg(ctor)
                        .is_some_and(|cv| is_group_splitter_expr(checker, cv, &group_vars));
                    receiver_cv_is_group = Some((is_group, target_range));
                } else {
                    receiver_cv_is_group = None;
                }
            }
            if is_group_splitter_expr(checker, value, &group_vars) {
                group_vars.insert(target);
            } else {
                group_vars.remove(target);
            }
        } else if let Stmt::Expr(expr_stmt) = stmt
            && let Some(set_params) = receiver_set_params_call(&expr_stmt.value, receiver_name)
        {
            apply_set_params(
                checker,
                set_params,
                &group_vars,
                &mut receiver_cv_is_group,
                None,
            );
        }
    }

    let Some((true, assign_range)) = receiver_cv_is_group else {
        return false;
    };
    checker
        .semantic()
        .resolve_name(receiver)
        .is_some_and(|bid| checker.semantic().binding(bid).range() == assign_range)
}

fn apply_set_params<'a>(
    checker: &Checker<'a>,
    set_params: &'a ExprCall,
    group_vars: &FxHashSet<&str>,
    receiver_cv_is_group: &mut Option<(bool, TextRange)>,
    rebound_range: Option<TextRange>,
) {
    let Some((_, existing_range)) = *receiver_cv_is_group else {
        return;
    };
    let range = rebound_range.unwrap_or(existing_range);
    if let Some(cv_kw) = set_params.arguments.find_keyword("cv") {
        *receiver_cv_is_group = Some((
            is_group_splitter_expr(checker, &cv_kw.value, group_vars),
            range,
        ));
    } else if has_keyword_unpacking(&set_params.arguments) {
        *receiver_cv_is_group = Some((false, range));
    } else if rebound_range.is_some() {
        *receiver_cv_is_group = Some((receiver_cv_is_group.is_some_and(|(v, _)| v), range));
    }
}

fn receiver_set_params_call<'a>(expr: &'a Expr, receiver_name: &str) -> Option<&'a ExprCall> {
    let Expr::Call(call) = expr else {
        return None;
    };
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return None;
    };
    if attr.attr.as_str() == "set_params"
        && matches!(attr.value.as_ref(), Expr::Name(n) if n.id.as_str() == receiver_name)
    {
        Some(call)
    } else {
        None
    }
}

fn single_name_assignment(stmt: &Stmt) -> Option<(&str, TextRange, &Expr)> {
    match stmt {
        Stmt::Assign(assign) if assign.targets.len() == 1 => match &assign.targets[0] {
            Expr::Name(n) => Some((n.id.as_str(), n.range(), assign.value.as_ref())),
            _ => None,
        },
        Stmt::AnnAssign(ann) => match (ann.target.as_ref(), ann.value.as_deref()) {
            (Expr::Name(n), Some(val)) => Some((n.id.as_str(), n.range(), val)),
            _ => None,
        },
        _ => None,
    }
}

fn is_group_splitter_expr<'a>(
    checker: &Checker<'a>,
    expr: &'a Expr,
    group_vars: &FxHashSet<&str>,
) -> bool {
    match expr {
        Expr::Call(call) => is_group_splitter_call(checker, call),
        Expr::Name(name) => {
            group_vars.contains(name.id.as_str())
                || checker.all_assignments_match(
                    expr,
                    |rhs| matches!(rhs, Expr::Call(call) if is_group_splitter_call(checker, call)),
                )
        }
        _ => false,
    }
}

fn is_group_splitter_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    if !checker.resolves_unambiguously_to_module(&call.func, "sklearn") {
        return false;
    }
    checker
        .semantic()
        .resolve_qualified_name(&call.func)
        .is_some_and(|qname| {
            matches!(
                qname.segments(),
                ["sklearn", .., name] if GROUP_SPLITTERS.contains(name)
            )
        })
}

fn preceding_statements_in_scope<'a>(checker: &Checker<'a>) -> Vec<&'a Stmt> {
    let stack: Vec<&'a Stmt> = checker.semantic().current_statements().collect();
    if stack.is_empty() {
        return Vec::new();
    }
    let scope_idx = stack.iter().enumerate().skip(1).find_map(|(idx, stmt)| {
        matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)).then_some(idx)
    });

    let mut preceding = Vec::new();
    let top_idx = scope_idx.map_or(stack.len() - 1, |idx| idx - 1);
    for idx in (0..=top_idx).rev() {
        let child = stack[idx];
        let parent_block = if idx == top_idx {
            match scope_idx {
                Some(si) => containing_block(stack[si], child),
                None => Some(checker.module_body()),
            }
        } else {
            containing_block(stack[idx + 1], child)
        };
        if let Some(block) = parent_block {
            for stmt in block {
                if std::ptr::eq(stmt, child) {
                    break;
                }
                preceding.push(stmt);
            }
        }
    }
    preceding
}

fn containing_block<'a>(parent: &'a Stmt, child: &'a Stmt) -> Option<&'a [Stmt]> {
    let contains = |block: &[Stmt]| block.iter().any(|stmt| std::ptr::eq(stmt, child));
    match parent {
        Stmt::FunctionDef(f) => contains(&f.body).then_some(&f.body),
        Stmt::ClassDef(c) => contains(&c.body).then_some(&c.body),
        Stmt::If(if_stmt) => {
            if contains(&if_stmt.body) {
                return Some(&if_stmt.body);
            }
            if_stmt
                .elif_else_clauses
                .iter()
                .find_map(|clause| contains(&clause.body).then_some(clause.body.as_slice()))
        }
        Stmt::For(f) => contains(&f.body)
            .then_some(f.body.as_slice())
            .or_else(|| contains(&f.orelse).then_some(f.orelse.as_slice())),
        Stmt::While(w) => contains(&w.body)
            .then_some(w.body.as_slice())
            .or_else(|| contains(&w.orelse).then_some(w.orelse.as_slice())),
        Stmt::With(w) => contains(&w.body).then_some(&w.body),
        Stmt::Try(t) => contains(&t.body)
            .then_some(t.body.as_slice())
            .or_else(|| contains(&t.orelse).then_some(t.orelse.as_slice()))
            .or_else(|| contains(&t.finalbody).then_some(t.finalbody.as_slice()))
            .or_else(|| {
                t.handlers.iter().find_map(|handler| {
                    let ExceptHandler::ExceptHandler(h) = handler;
                    contains(&h.body).then_some(h.body.as_slice())
                })
            }),
        Stmt::Match(m) => m
            .cases
            .iter()
            .find_map(|case| contains(&case.body).then_some(case.body.as_slice())),
        _ => None,
    }
}
