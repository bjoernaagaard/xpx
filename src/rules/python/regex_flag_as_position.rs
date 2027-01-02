use ruff_python_ast::helpers::map_subscript;
use ruff_python_ast::{Arguments, Expr, ExprCall, Operator, Stmt};
use ruff_python_semantic::BindingKind;
use ruff_text_size::Ranged;

use super::{bound_parameter, imported, sole_binding};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::lists_every_argument;

pub static RULE: RuleMeta = RuleMeta {
    id: "python/regex-flag-as-position",
    name: "regex-flag-as-position",
    pack: Pack::Python,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Do not use regex flags as search positions or replacement and split limits.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    let sem = checker.semantic();
    if !(2..=4).contains(&args.len())
        || !lists_every_argument(args)
        || sem.in_annotation()
        || sem.in_type_alias_value()
        || sem.in_type_checking_block()
    {
        return;
    }

    // Ruff B034 owns positional limits on module functions, not on Pattern methods.
    if (args.find_keyword("count").is_some() || args.find_keyword("maxsplit").is_some())
        && let Some(name) = sem.resolve_qualified_name(&call.func)
        && let ["re", function @ ("sub" | "subn" | "split")] = name.segments()
        && imported(checker, &call.func, "re")
    {
        if !matches!(
            args.find_argument_value("pattern", 0),
            Some(Expr::StringLiteral(_) | Expr::BytesLiteral(_))
        ) {
            return;
        }
        let flags = "pass it as `flags=`";
        if *function == "split" {
            check_slots(checker, args, &["pattern", "string"], &["maxsplit"], flags);
        } else {
            check_slots(
                checker,
                args,
                &["pattern", "repl", "string"],
                &["count"],
                flags,
            );
        }
        return;
    }

    let Expr::Attribute(method) = &*call.func else {
        return;
    };
    let (required, numeric): (&[&str], &[&str]) = match method.attr.as_str() {
        "search" | "match" | "fullmatch" | "findall" | "finditer" => {
            (&["string"], &["pos", "endpos"])
        }
        "sub" | "subn" => (&["repl", "string"], &["count"]),
        "split" => (&["string"], &["maxsplit"]),
        _ => return,
    };
    if is_pattern(checker, &method.value) {
        check_slots(checker, args, required, numeric, "pass it to `re.compile`");
    }
}

fn check_slots(
    checker: &mut Checker<'_>,
    args: &Arguments,
    required: &[&str],
    numeric: &[&str],
    advice: &str,
) {
    if required
        .iter()
        .enumerate()
        .any(|(index, name)| args.find_argument_value(name, index).is_none())
    {
        return;
    }
    let slots = || {
        numeric.iter().enumerate().filter_map(|(index, name)| {
            args.find_argument_value(name, required.len() + index)
                .map(|arg| (name, arg))
        })
    };
    // Extra or conflicting arguments (including an existing flags=) make the advice ambiguous.
    if required.len() + slots().count() != args.len() {
        return;
    }
    for (name, arg) in slots() {
        let Some(value) = flag_value(checker, arg, 8).filter(|&value| value != 0) else {
            continue;
        };
        let parameter = match *name {
            "pos" => "start position `pos`",
            "endpos" => "end position `endpos`",
            "count" => "replacement limit `count`",
            _ => "split limit `maxsplit`",
        };
        checker.report(
            &RULE,
            arg.range(),
            format!("This flag sets the {parameter} to {value}. If you intended to change matching, {advice} instead."),
        );
    }
}

fn is_pattern(checker: &Checker<'_>, expr: &Expr) -> bool {
    let sem = checker.semantic();
    let compiled = |value: &Expr| {
        matches!(value, Expr::Call(call) if (1..=2).contains(&call.arguments.len())
            && call.arguments.find_argument_value("pattern", 0).is_some()
            && lists_every_argument(&call.arguments)
            && sem.matches_qualified_name(&call.func, &["re", "compile"])
            && imported(checker, &call.func, "re"))
    };
    if !expr.is_name_expr() {
        return compiled(expr);
    }
    let Some(id) = sole_binding(checker, expr) else {
        return false;
    };
    let binding = sem.binding(id);
    let annotated = |annotation: &Expr| {
        let base = map_subscript(annotation);
        sem.matches_qualified_name(base, &["re", "Pattern"]) && imported(checker, base, "re")
    };
    match (&binding.kind, binding.statement(sem)) {
        (BindingKind::Argument, Some(Stmt::FunctionDef(func))) => {
            bound_parameter(&func.parameters, binding).is_some_and(|param| {
                param.annotation().is_some_and(annotated)
                    && !param.default().is_some_and(Expr::is_literal_expr)
            })
        }
        (BindingKind::Assignment, Some(stmt)) => {
            let declaration = match stmt {
                Stmt::Assign(_) => sem.scopes[binding.scope]
                    .shadowed_binding(id)
                    .and_then(|previous| sem.binding(previous).statement(sem)),
                _ => Some(stmt),
            };
            let pattern_type =
                matches!(declaration, Some(Stmt::AnnAssign(ann)) if annotated(&ann.annotation));
            checker.all_assignments_match(expr, |value| {
                compiled(value) || (pattern_type && !value.is_literal_expr())
            })
        }
        _ => false,
    }
}

fn flag_value(checker: &Checker<'_>, expr: &Expr, depth: u8) -> Option<u16> {
    if let Expr::BinOp(op) = expr {
        if op.op != Operator::BitOr || depth == 0 {
            return None;
        }
        return Some(
            flag_value(checker, &op.left, depth - 1)? | flag_value(checker, &op.right, depth - 1)?,
        );
    }
    let name = checker.semantic().resolve_qualified_name(expr)?;
    let (["re", flag] | ["re", "RegexFlag", flag]) = name.segments() else {
        return None;
    };
    if !imported(checker, expr, "re") {
        return None;
    }
    match *flag {
        "NOFLAG" => Some(0),
        "I" | "IGNORECASE" => Some(2),
        "L" | "LOCALE" => Some(4),
        "M" | "MULTILINE" => Some(8),
        "S" | "DOTALL" => Some(16),
        "U" | "UNICODE" => Some(32),
        "X" | "VERBOSE" => Some(64),
        "DEBUG" => Some(128),
        "A" | "ASCII" => Some(256),
        _ => None,
    }
}
