use ruff_python_ast::{Arguments, Expr, ExprCall, Stmt};
use ruff_python_semantic::{Binding, BindingKind};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{current_suite, int_value, method_call, unique_eager_binding};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/memory-stream-truncate-without-seek",
    name: "memory-stream-truncate-without-seek",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Rewind StringIO and BytesIO when clearing them for reuse.",
};

// Bound repeated checks on the same buffer in generated code.
const MAX_REFERENCES: usize = 128;

pub fn check(checker: &mut Checker<'_>, expr: &Expr) {
    let Some((attr, args)) = method_call(expr) else {
        return;
    };
    if attr.attr.as_str() != "truncate"
        || !args.keywords.is_empty()
        || !matches!(args.args.as_ref(), [size] if super::integer(size, 0))
    {
        return;
    }
    let Expr::Name(name) = attr.value.as_ref() else {
        return;
    };
    let Some(next) = current_suite(checker).and_then(|suite| suite.next_sibling()) else {
        return;
    };
    let Some(id) = unique_eager_binding(checker, &attr.value, None) else {
        return;
    };
    let binding = checker.semantic().binding(id);
    let Some(ctor) = stream_constructor(checker, binding) else {
        return;
    };
    if reused_without_rewind(checker, binding, ctor, next) {
        checker.report(
            &RULE,
            expr.range(),
            format!(
                "truncate(0) does not move the stream position. If the next write starts past zero, it fills the gap with NUL characters. Call {}.seek(0) first, or create a new buffer.",
                name.id
            ),
        );
    }
}

fn stream_constructor<'a>(checker: &Checker<'a>, binding: &Binding<'a>) -> Option<&'a ExprCall> {
    let sem = checker.semantic();
    if binding.scope != sem.scope_id || sem.current_scope().uses_star_imports() {
        return None;
    }
    let stmt = binding.statement(sem)?;
    let value = match (&binding.kind, stmt) {
        (BindingKind::Assignment, _) => super::assignment(stmt)?.1,
        (BindingKind::WithItemVar, Stmt::With(with)) if !with.is_async => {
            if !with.range().contains_range(sem.current_statement().range()) {
                return None;
            }
            let item = with.items.iter().find(|item| {
                matches!(item.optional_vars.as_deref(), Some(Expr::Name(n)) if n.range() == binding.range())
            })?;
            &item.context_expr
        }
        _ => return None,
    };
    let ctor = value.as_call_expr()?;
    let head = crate::checker::expr_head_name(&ctor.func)?;
    (matches!(
        sem.resolve_qualified_name(&ctor.func)?.segments(),
        ["io", "BytesIO" | "StringIO"]
    ) && checker.resolves_unambiguously_to_module(&ctor.func, "io")
        && !checker.is_shadowed_by_active_type_param(
            &head.id,
            checker.eager_head_binding_scope(&ctor.func),
        ))
    .then_some(ctor)
}

fn reused_without_rewind(
    checker: &Checker<'_>,
    binding: &Binding<'_>,
    ctor: &ExprCall,
    next: &Stmt,
) -> bool {
    if binding.references.len() > MAX_REFERENCES {
        return false;
    }
    let sem = checker.semantic();
    let truncate = sem.current_statement();
    let mut advanced = checker.in_loop()
        && sem.current_statements().any(|stmt| {
            let body = match stmt {
                Stmt::For(f) => &f.body,
                Stmt::While(w) => &w.body,
                _ => return false,
            };
            // A constructor inside the loop makes a fresh buffer on each iteration.
            binding.start() < stmt.start() && body.last().is_some_and(|s| truncate.end() <= s.end())
        });
    let mut reused = false;
    for id in binding.references() {
        let reference = sem.reference(id);
        if reference.scope_id() != sem.scope_id || !reference.is_load() {
            continue;
        }
        let method = reference
            .expression_id()
            .and_then(|node| sem.expressions(node).nth(2))
            .and_then(method_call)
            .filter(|(attr, _)| attr.value.range() == reference.range())
            .map(|(attr, args)| (attr.attr.as_str(), args));
        let before = reference.start() < truncate.start();
        let in_next = next.range().contains_range(reference.range());
        match method {
            // A positive absolute offset advances the cursor. Other seeks may rewind it.
            Some(("seek", args)) if before && seeks_forward(args) => advanced = true,
            Some(("seek", _)) => return false,
            Some(("write" | "writelines", args))
                if args.args.first().is_some_and(could_be_nonempty) =>
            {
                advanced |= before;
                reused |= in_next;
            }
            Some(("read" | "readline" | "read1", args))
                if before
                    && !matches!(args.args.first(), Some(size) if super::integer(size, 0)) =>
            {
                advanced |= has_initial_data(ctor);
            }
            Some(("readlines", _)) if before => advanced |= has_initial_data(ctor),
            // The buffer can also be passed to another writer, e.g. block.dump(file=buf).
            None if in_next && !matches!(next, Stmt::Raise(_) | Stmt::Return(_)) => reused = true,
            _ => {}
        }
    }
    advanced && reused
}

fn seeks_forward(args: &Arguments) -> bool {
    match args.args.as_ref() {
        [offset] => matches!(int_value(offset), Some(1..)),
        [offset, whence] => super::integer(whence, 0) && matches!(int_value(offset), Some(1..)),
        _ => false,
    }
}

fn has_initial_data(ctor: &ExprCall) -> bool {
    ctor.arguments
        .find_argument_value("initial_value", 0)
        .or_else(|| crate::rules::keyword_value(ctor, "initial_bytes"))
        .is_some_and(could_be_nonempty)
}

fn could_be_nonempty(expr: &Expr) -> bool {
    match expr {
        Expr::NoneLiteral(_) => false,
        Expr::StringLiteral(s) => !s.value.is_empty(),
        Expr::BytesLiteral(b) => !b.value.is_empty(),
        Expr::List(l) => !l.elts.is_empty(),
        Expr::Tuple(t) => !t.elts.is_empty(),
        _ => true,
    }
}
