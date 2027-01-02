use ruff_python_ast::{Arguments, Expr, ExprCall, Stmt};
use ruff_python_semantic::{Binding, BindingKind};
use ruff_text_size::{Ranged, TextSize};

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
        let Some(node) = reference.expression_id().filter(|_| reference.is_load()) else {
            continue;
        };
        let local = reference.scope_id() == sem.scope_id;
        let in_next = local && next.range().contains_range(reference.range());
        let mut parents = sem.expressions(node).skip(1);
        if let Some(Expr::Call(call)) = parents.next() {
            // A writer may take the buffer directly, e.g. block.dump(file=buf).
            reused |= in_next
                && call.func.range() != reference.range()
                && is_possible_writer(checker, next, call);
            continue;
        }
        let Some((attr, args)) = parents.next().and_then(method_call) else {
            continue;
        };
        if attr.value.range() != reference.range() {
            continue;
        }
        let method = attr.attr.as_str();
        // A nested helper may rewind this buffer, but its writes need not execute.
        if method == "seek"
            && (!local || reference.start() >= truncate.start() || !seeks_forward(args))
        {
            return false;
        }
        if !local {
            continue;
        }
        let writes = writes_data(method, args);
        reused |= in_next && writes;
        if !advanced
            && reference.start() < truncate.start()
            && (writes || method == "seek" || reads_data(method, args, ctor))
        {
            advanced = !in_sibling_branch(checker, reference.start());
        }
    }
    advanced && reused
}

fn is_possible_writer(checker: &Checker<'_>, next: &Stmt, call: &ExprCall) -> bool {
    !matches!(next, Stmt::Assert(_) | Stmt::Raise(_) | Stmt::Return(_))
        && !matches!(
            checker.semantic().resolve_builtin_symbol(&call.func),
            Some(
                "isinstance"
                    | "type"
                    | "id"
                    | "repr"
                    | "str"
                    | "bool"
                    | "getattr"
                    | "hasattr"
                    | "len"
            )
        )
}

fn in_sibling_branch(checker: &Checker<'_>, pos: TextSize) -> bool {
    let sem = checker.semantic();
    let truncate = sem.current_statement().start();
    // Only the innermost statement containing both uses can separate them.
    // Tests and guards can execute even if their branch bodies are skipped.
    let earlier_body = |body: &[Stmt]| {
        body.first().is_some_and(|s| s.start() <= pos)
            && body
                .last()
                .is_some_and(|s| pos < s.end() && s.end() <= truncate)
    };
    match sem.current_statements().find(|stmt| stmt.start() <= pos) {
        Some(Stmt::If(stmt)) => {
            let clauses = &stmt.elif_else_clauses;
            earlier_body(&stmt.body)
                || clauses
                    .get(clauses.partition_point(|c| c.end() <= pos))
                    .is_some_and(|c| earlier_body(&c.body))
        }
        Some(Stmt::Match(stmt)) => stmt
            .cases
            .get(stmt.cases.partition_point(|c| c.end() <= pos))
            .is_some_and(|c| earlier_body(&c.body)),
        Some(Stmt::Try(stmt)) => {
            // Handlers exclude `else` and each other (except for `except*`), but not `finally`.
            let handlers = &stmt.handlers;
            handlers
                .get(handlers.partition_point(|h| h.end() <= pos))
                .is_some_and(|h| h.start() <= pos && h.end() <= truncate)
                && stmt.finalbody.first().is_none_or(|s| truncate < s.start())
                && (!stmt.is_star || stmt.orelse.first().is_some_and(|s| s.start() <= truncate))
        }
        _ => false,
    }
}

fn seeks_forward(args: &Arguments) -> bool {
    if !args.keywords.is_empty() {
        return false;
    }
    match args.args.as_ref() {
        [offset] => matches!(int_value(offset), Some(1..)),
        [offset, whence] => super::integer(whence, 0) && matches!(int_value(offset), Some(1..)),
        _ => false,
    }
}

fn writes_data(method: &str, args: &Arguments) -> bool {
    match (method, args.args.first()) {
        ("writelines", Some(Expr::List(lines))) => lines.elts.iter().any(could_be_nonempty),
        ("writelines", Some(Expr::Tuple(lines))) => lines.elts.iter().any(could_be_nonempty),
        ("write" | "writelines", Some(value)) => could_be_nonempty(value),
        _ => false,
    }
}

fn reads_data(method: &str, args: &Arguments, ctor: &ExprCall) -> bool {
    let reads = match method {
        "read" | "readline" | "read1" => {
            !matches!(args.args.first(), Some(size) if super::integer(size, 0))
        }
        "readlines" => true,
        _ => false,
    };
    reads
        && ctor
            .arguments
            .find_argument_value("initial_value", 0)
            .or_else(|| crate::rules::keyword_value(ctor, "initial_bytes"))
            .is_some_and(could_be_nonempty)
}

fn could_be_nonempty(expr: &Expr) -> bool {
    match expr {
        Expr::NoneLiteral(_) => false,
        Expr::StringLiteral(s) => !s.value.is_empty(),
        Expr::BytesLiteral(b) => !b.value.is_empty(),
        _ => true,
    }
}
