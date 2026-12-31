use ruff_python_ast::token::TokenKind;
use ruff_python_ast::traversal::EnclosingSuite;
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_python_semantic::{
    BindingId, BindingKind, ResolvedReferenceId, Scope, ScopeKind, SemanticModel,
};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{current_suite, lists_every_argument};

use super::{
    assigned_call, has_member_override, is_context, multiprocessing_member, sole_local,
    unambiguous_head,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "multiprocessing/join-before-queue-get",
    name: "join-before-queue-get",
    pack: Pack::Multiprocessing,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Drain a child queue before joining the producer.",
};

pub fn check(checker: &mut Checker<'_>, process: &ExprCall, id: BindingId) {
    if let Some(join) = blocking_join(checker, process, id) {
        checker.report(
            &RULE,
            join.range(),
            "The child can block flushing this queue while the parent waits in join(). Receive its result before joining, and handle producer failure.",
        );
    }
}

// Start at the unique assignment so repeated joins cannot rescan the same process.
fn blocking_join<'a>(
    checker: &Checker<'a>,
    process: &ExprCall,
    id: BindingId,
) -> Option<&'a ExprCall> {
    let args = &process.arguments;
    if args.len() < 2 || !lists_every_argument(args) {
        return None;
    }
    let target = args.find_argument_value("target", 1)?;
    let name = target.as_name_expr()?;
    let values = &args.find_argument_value("args", 3)?.as_tuple_expr()?.elts;
    let sem = checker.semantic();
    let join = started_join(sem, id)?;
    if values.iter().any(Expr::is_starred_expr)
        || args
            .find_argument_value("kwargs", 4)
            .is_some_and(|kw| !matches!(kw, Expr::Dict(d) if d.is_empty()))
        || sem.current_scope().kind.is_class()
        || sem.current_scopes().any(Scope::uses_star_imports)
    {
        return None;
    }
    let context = constructor(checker, &process.func, "Process")?;
    let binding = sem.binding(sem.only_binding(name)?);
    let BindingKind::FunctionDefinition(scope) = binding.kind else {
        return None;
    };
    let ScopeKind::Function(worker) = sem.scopes[scope].kind else {
        return None;
    };
    // Even a yield after put makes the whole target lazy. Bound work for reused targets.
    let tokens = checker.tokens().in_range(worker.range());
    let params = &worker.parameters;
    if worker.is_async
        || !worker.decorator_list.is_empty()
        || !unambiguous_head(checker, target)
        || checker.externally_rebound(binding.scope, &name.id)
        || tokens.len() > 1024
        || tokens.iter().any(|token| token.kind() == TokenKind::Yield)
        || values.len() > params.posonlyargs.len() + params.args.len()
        || params
            .iter_non_variadic_params()
            .skip(values.len())
            .any(|p| p.default.is_none())
    {
        return None;
    }
    let suite = current_suite(checker)?;
    let positional = params.iter_non_variadic_params();
    values.iter().zip(positional).find_map(|(arg, param)| {
        if received_queue(checker, &suite, arg, join)? != context {
            return None;
        }
        let param = param.parameter.name.as_str();
        let binding = sem.binding(sem.scopes[scope].get(param)?);
        let [send] = binding.references.as_slice() else {
            return None;
        };
        let (stmt, call) = operation(sem, *send, &["put"])?;
        (matches!(binding.kind, BindingKind::Argument)
            && !checker.externally_rebound(scope, param)
            && call.arguments.find_argument_value("obj", 0).is_some()
            && reaches(&worker.body, stmt))
        .then_some(join)
    })
}

fn started_join<'a>(sem: &SemanticModel<'a>, id: BindingId) -> Option<&'a ExprCall> {
    let [start, join, rest @ ..] = sem.binding(id).references.as_slice() else {
        return None;
    };
    if sem.reference(*start).scope_id() != sem.scope_id
        || sem.reference(*join).scope_id() != sem.scope_id
    {
        return None;
    }
    let (_, start) = operation(sem, *start, &["start"])?;
    let (_, join) = operation(sem, *join, &["join"])?;
    let timeout = join.arguments.find_argument_value("timeout", 0);
    let unbounded = join.arguments.is_empty()
        || (join.arguments.len() == 1 && timeout.is_some_and(Expr::is_none_literal_expr));
    (start.arguments.is_empty()
        && unbounded
        && sem.binding(id).end() < start.start()
        && start.end() < join.start()
        && rest.iter().all(|&id| {
            sem.reference(id).scope_id() == sem.scope_id && operation(sem, id, &["close"]).is_some()
        }))
    .then_some(join)
}

#[derive(PartialEq)]
enum Context<'a> {
    Default,
    Named(BindingId),
    Method(&'a str),
}

fn constructor<'a>(checker: &Checker<'_>, func: &'a Expr, member: &str) -> Option<Context<'a>> {
    if multiprocessing_member(checker, func, member) {
        return (!has_member_override(checker, func, member)).then_some(Context::Default);
    }
    let attr = func.as_attribute_expr()?;
    if attr.attr.as_str() != member
        || !is_context(checker, &attr.value)
        || has_member_override(checker, func, member)
    {
        return None;
    }
    match attr.value.as_ref() {
        Expr::Name(name) => Some(Context::Named(checker.semantic().only_binding(name)?)),
        Expr::Call(call) if call.arguments.keywords.is_empty() => {
            match call.arguments.args.as_ref() {
                [] => Some(Context::Default),
                [Expr::StringLiteral(s)] => Some(Context::Method(s.value.to_str())),
                _ => None,
            }
        }
        _ => None,
    }
}

fn received_queue<'a>(
    checker: &Checker<'a>,
    suite: &[Stmt],
    arg: &Expr,
    join: &ExprCall,
) -> Option<Context<'a>> {
    let sem = checker.semantic();
    let id = sem.only_binding(arg.as_name_expr()?)?;
    let binding = sem.binding(id);
    let [passed, received, rest @ ..] = binding.references.as_slice() else {
        return None;
    };
    // The first use must pass this queue to this process, not to an alias or
    // another consumer. Deferred reads can be recorded after the parent's get.
    if sem.reference(*passed).range() != arg.range() || binding.scope != sem.scope_id {
        return None;
    }
    let (read, get) = operation(sem, *received, &["get"])?;
    let stmt = binding.statement(sem)?;
    let (name, queue) = assigned_call(stmt)?;
    let origin = EnclosingSuite::new(suite, stmt.into())?;
    if get.start() < join.end()
        || sole_local(checker, name) != Some(id)
        || !reaches(origin.next_siblings(), read)
        || !rest.iter().all(|&id| {
            sem.reference(id).scope_id() == sem.scope_id
                && operation(sem, id, &["get", "close", "join_thread"]).is_some()
        })
    {
        return None;
    }
    ["Queue", "SimpleQueue"]
        .iter()
        .find_map(|member| constructor(checker, &queue.func, member))
}

// Follow the resolved receiver up to its call. A direct argument such as
// print(q.get()) is eager too, unlike a conditional or a deferred callback.
fn operation<'a>(
    sem: &SemanticModel<'a>,
    id: ResolvedReferenceId,
    methods: &[&str],
) -> Option<(&'a Stmt, &'a ExprCall)> {
    let node = sem.reference(id).expression_id()?;
    let mut parents = sem.expressions(node).skip(1);
    let attr = parents.next()?.as_attribute_expr()?;
    let call = parents.next()?.as_call_expr()?;
    if call.func.range() != attr.range() || !methods.contains(&attr.attr.as_str()) {
        return None;
    }
    let stmt = sem.statement(node);
    let value = match stmt {
        Stmt::Expr(s) => &*s.value,
        Stmt::Assign(s) => &*s.value,
        Stmt::AnnAssign(s) => s.value.as_deref()?,
        Stmt::Return(s) => s.value.as_deref()?,
        _ => return None,
    };
    let eager = value.range() == call.range()
        || (attr.attr.as_str() == "get"
            && parents.next()?.range() == value.range()
            && value.is_call_expr());
    eager.then_some((stmt, call))
}

// References identify the endpoints. Decline long or branching paths.
fn reaches(body: &[Stmt], end: &Stmt) -> bool {
    use Stmt::{AnnAssign, Assign, AugAssign, Expr, Pass};
    for stmt in body.iter().take(32) {
        match stmt {
            _ if stmt.range() == end.range() => return true,
            Expr(_) | Assign(_) | AnnAssign(_) | AugAssign(_) | Pass(_) => (),
            _ => return false,
        }
    }
    false
}
