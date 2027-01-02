use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_python_semantic::analyze::typing::find_binding_value;
use ruff_text_size::Ranged;

use super::{imported, is_builtin, sole_binding};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::lists_every_argument;

pub static RULE: RuleMeta = RuleMeta {
    id: "python/gzip-fileobj-without-mode",
    name: "gzip-fileobj-without-mode",
    pack: Pack::Python,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Pass an explicit mode when GzipFile would infer it from a writable file object.",
};

enum FileMode {
    BinaryUpdate,
    TextUpdate,
    Write(&'static str),
}

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    let Some(fileobj) = args.find_argument_value("fileobj", 3) else {
        return;
    };
    if !lists_every_argument(args)
        || (args.args.len() > 3 && args.find_keyword("fileobj").is_some())
        || (args.args.len() > 1 && args.find_keyword("mode").is_some())
        || args
            .find_argument_value("mode", 1)
            .is_some_and(|mode| !mode.is_none_literal_expr())
        || !is_gzip_file(checker, &call.func)
    {
        return;
    }
    let Some(mode) = file_mode(checker, fileobj) else {
        return;
    };
    match mode {
        FileMode::BinaryUpdate => checker.report(
            &RULE,
            call.range(),
            "Python 3.15 opens this GzipFile for writing (3.13 and 3.14 read it), because a w+ file now reports mode 'wb+'. Pass mode=\"rb\" to read or mode=\"wb\" to write.",
        ),
        FileMode::TextUpdate => checker.report(
            &RULE,
            call.range(),
            "GzipFile needs a binary file object, not a text stream. Open the file in binary mode and pass mode=\"rb\" to read or mode=\"wb\" to write.",
        ),
        FileMode::Write(mode) => checker.report_full(
            &RULE,
            Severity::Warning,
            call.range(),
            format!("GzipFile warns when it takes write mode from fileobj. Pass mode=\"{mode}\"."),
            None,
        ),
    }
}

fn is_gzip_file(checker: &Checker<'_>, func: &Expr) -> bool {
    let Some(name) = checker.semantic().resolve_qualified_name(func) else {
        return false;
    };
    match name.segments() {
        ["gzip", "GzipFile"] => imported(checker, func, "gzip"),
        ["compression", "gzip", "GzipFile"] => imported(checker, func, "compression"),
        _ => false,
    }
}

fn file_mode(checker: &Checker<'_>, fileobj: &Expr) -> Option<FileMode> {
    if let Expr::Call(call) = fileobj {
        return opened_mode(checker, call);
    }
    fileobj.as_name_expr()?;
    let sem = checker.semantic();
    let binding = sem.binding(sole_binding(checker, fileobj)?);
    match binding.statement(sem)? {
        Stmt::Assign(assign) if assign.value.is_call_expr() => {}
        Stmt::AnnAssign(_) => {}
        Stmt::With(with) if !with.is_async => {}
        _ => return None,
    }
    let origin = find_binding_value(binding, sem)?.as_call_expr()?;
    checker.with_eval_scope(binding.scope, || opened_mode(checker, origin))
}

fn opened_mode(checker: &Checker<'_>, call: &ExprCall) -> Option<FileMode> {
    let args = &call.arguments;
    if !lists_every_argument(args) {
        return None;
    }
    let name = checker.semantic().resolve_qualified_name(&call.func)?;
    let temporary = match name.segments() {
        ["tempfile", "TemporaryFile" | "NamedTemporaryFile"]
            if imported(checker, &call.func, "tempfile") =>
        {
            true
        }
        ["io", "open"] if imported(checker, &call.func, "io") => false,
        ["" | "builtins", "open"] if is_builtin(checker, &call.func, "open") => false,
        _ => return None,
    };
    let position = if temporary {
        0
    } else {
        args.find_argument_value("file", 0)?;
        1
    };
    if args.args.len() > position && args.find_keyword("mode").is_some() {
        return None;
    }
    let Some(mode) = args.find_argument_value("mode", position) else {
        return temporary.then_some(FileMode::BinaryUpdate);
    };
    match mode.as_string_literal_expr()?.value.to_str() {
        "w+b" | "wb+" | "bw+" | "b+w" | "+wb" | "+bw" => Some(FileMode::BinaryUpdate),
        "w+" | "+w" | "w+t" | "wt+" | "tw+" | "t+w" | "+wt" | "+tw" => Some(FileMode::TextUpdate),
        "wb" | "bw" if !temporary => Some(FileMode::Write("wb")),
        "ab" | "ba" if !temporary => Some(FileMode::Write("ab")),
        "xb" | "bx" if !temporary => Some(FileMode::Write("xb")),
        _ => None,
    }
}
