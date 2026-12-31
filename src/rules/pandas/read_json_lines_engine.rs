use ruff_python_ast::helpers::{any_over_expr, is_const_true};
use ruff_python_ast::{Expr, ExprCall};
use ruff_python_semantic::{BindingKind, ScopeId};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{append_argument, is_name, is_pandas_function, lists_every_argument, qualified_in};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/read-json-lines-engine",
    name: "read-json-lines-engine",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Read a JSON Lines file with the pyarrow engine instead of one line at a time.",
};

/// Check `pd.read_json(path, lines=True)` and `pd.DataFrame([json.loads(line) for line in file])`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    if reads_lines_without_engine(checker, call) {
        let fix = lists_every_argument(&call.arguments)
            .then(|| append_argument(checker, &call.arguments, "engine=\"pyarrow\""))
            .flatten();
        checker.report_full(
            &RULE,
            RULE.severity,
            call.range(),
            "read_json with lines=True parses one line at a time. Pass engine=\"pyarrow\" to \
             parse the file on several threads.",
            fix,
        );
    } else if call
        .arguments
        .args
        .first()
        .is_some_and(|records| parses_each_line(checker, records))
        && is_pandas_function(checker, &call.func, "DataFrame")
    {
        checker.report(
            &RULE,
            call.range(),
            "This parses one line at a time in Python. Read the file with pd.read_json(path, \
             lines=True, engine=\"pyarrow\").",
        );
    }
}

/// With `chunksize` or `nrows`, or a text stream, the pyarrow engine raises.
fn reads_lines_without_engine<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> bool {
    let arguments = &call.arguments;
    arguments
        .find_keyword("lines")
        .is_some_and(|lines| is_const_true(&lines.value))
        && ["engine", "chunksize", "nrows"]
            .iter()
            .all(|name| arguments.find_keyword(name).is_none())
        && is_pandas_function(checker, &call.func, "read_json")
        && !arguments
            .find_argument_value("path_or_buf", 0)
            .is_some_and(|source| is_known_text_source(checker, source))
}

fn is_known_text_source<'a>(checker: &Checker<'a>, source: &'a Expr) -> bool {
    makes_text_buffer(source)
        || opens_text_file(checker, source)
        || makes_io_string_io(checker, source)
        || checker.all_assignments_match(source, makes_text_buffer)
        || (checker.eager_head_binding_scope(source) == Some(checker.semantic().scope_id)
            && checker.all_assignments_match(source, |assigned| {
                opens_text_file(checker, assigned) || makes_io_string_io(checker, assigned)
            }))
}

fn makes_text_buffer(source: &Expr) -> bool {
    any_over_expr(source, |expr| match expr {
        Expr::Name(name) => name.id.as_str() == "StringIO",
        Expr::Attribute(attr) => attr.attr.as_str() == "StringIO",
        _ => false,
    })
}

fn makes_io_string_io<'a>(checker: &Checker<'a>, source: &'a Expr) -> bool {
    matches!(
        source,
        Expr::Call(call)
            if qualified_in(checker, &call.func, "io")
                .is_some_and(|name| matches!(name.segments(), ["io", "StringIO"]))
    )
}

/// Returns `true` for a direct bare builtin `open(...)` call proven to open a text stream.
fn opens_text_file(checker: &Checker<'_>, source: &Expr) -> bool {
    let Expr::Call(call) = source else {
        return false;
    };
    is_builtin_open(checker, &call.func)
        && lists_every_argument(&call.arguments)
        && call.arguments.find_argument_value("file", 0).is_some()
        && call
            .arguments
            .find_argument_value("mode", 1)
            .is_none_or(|mode| {
                matches!(
                    mode,
                    Expr::StringLiteral(literal)
                        if matches!(literal.value.to_str(), "r" | "rt" | "r+")
                )
            })
}

fn is_builtin_open(checker: &Checker<'_>, func: &Expr) -> bool {
    let Expr::Name(name) = func else {
        return false;
    };
    let semantic = checker.semantic();
    if !semantic.match_builtin_expr(func, "open") {
        return false;
    }
    if name.id.as_str() == "open"
        && semantic.has_builtin_binding("open")
        && !semantic.global_scope().uses_star_imports()
        && !checker.externally_rebound(ScopeId::global(), "open")
    {
        return true;
    }
    let Some(scope) = checker.eager_head_binding_scope(func) else {
        return false;
    };
    if semantic.scopes[scope].uses_star_imports()
        || checker.externally_rebound(scope, name.id.as_str())
    {
        return false;
    }
    let mut saw_import = false;
    for id in semantic.scopes[scope].get_all(name.id.as_str()) {
        if semantic.rebinding_scopes(id).is_some() {
            return false;
        }
        match &semantic.binding(id).kind {
            BindingKind::Annotation | BindingKind::Builtin => {}
            BindingKind::FromImport(import)
                if import.qualified_name.segments() == ["builtins", "open"] =>
            {
                saw_import = true;
            }
            _ => return false,
        }
    }
    saw_import
}

/// Returns `true` for `json.loads(line) for line in file` as a list or a generator.
fn parses_each_line<'a>(checker: &Checker<'a>, records: &'a Expr) -> bool {
    let (record, clauses) = match records {
        Expr::ListComp(list) => (list.elt.as_ref(), &list.generators),
        Expr::Generator(generator) => (generator.elt.as_ref(), &generator.generators),
        _ => return false,
    };
    let ([clause], Expr::Call(parse)) = (clauses.as_slice(), record) else {
        return false;
    };
    let ([line], []) = (
        parse.arguments.args.as_ref(),
        parse.arguments.keywords.as_ref(),
    ) else {
        return false;
    };
    !clause.is_async
        && clause.ifs.is_empty()
        && clause
            .target
            .as_name_expr()
            .is_some_and(|target| is_name(line, target.id.as_str()))
        && qualified_in(checker, &parse.func, "json")
            .is_some_and(|name| matches!(name.segments(), ["json", "loads"]))
}
