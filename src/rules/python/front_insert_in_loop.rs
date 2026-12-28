use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    Expr, ExprAttribute, ExprCall, Stmt,
    helpers::any_over_stmt,
    traversal::{self, EnclosingSuite},
    whitespace::indentation,
};
use ruff_python_semantic::ScopeKind;
use ruff_source_file::LineRanges;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/front-insert-in-loop",
    name: "front-insert-in-loop",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid repeatedly shifting list contents by inserting at the front.",
};

const MESSAGE: &str = "Each insert at index 0 moves every item already in $L. Append in the loop and call $L.reverse() once after it, or start $L as collections.deque() and call $L.appendleft($X).";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, attr: &'a ExprAttribute) {
    let [index, item] = call.arguments.args.as_ref() else {
        return;
    };
    let Expr::Name(list) = attr.value.as_ref() else {
        return;
    };
    if !checker.in_loop()
        || !call.arguments.keywords.is_empty()
        || item.is_starred_expr()
        || !super::integer(index, 0)
    {
        return;
    }
    let sem = checker.semantic();
    let name = list.id.as_str();
    if !matches!(
        sem.current_scope().kind,
        ScopeKind::Function(_) | ScopeKind::Module
    ) || !sem.current_scope().has(name)
        || !checker.all_assignments_match(&attr.value, |e| match e {
            Expr::List(l) => l.elts.is_empty(),
            Expr::Call(c) => c.arguments.is_empty() && sem.match_builtin_expr(&c.func, "list"),
            _ => false,
        })
    {
        return;
    }
    let Some(loop_stmt) = sem.current_statements().find(|stmt| {
        let body = match stmt {
            Stmt::For(f) => &f.body,
            Stmt::While(w) => &w.body,
            _ => return false,
        };
        body.first().is_some_and(|s| s.start() <= call.start())
            && body.last().is_some_and(|s| s.end() >= call.end())
    }) else {
        return;
    };
    let message = MESSAGE
        .replace("$L", name)
        .replace("$X", checker.slice(item));
    let fix = reverse_after(checker, loop_stmt, call, name, item);
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

fn reverse_after<'a>(
    checker: &Checker<'a>,
    loop_stmt: &'a Stmt,
    call: &ExprCall,
    name: &str,
    item: &Expr,
) -> Option<Fix> {
    let body = match loop_stmt {
        Stmt::For(f) if f.orelse.is_empty() => &f.body,
        Stmt::While(w) if w.orelse.is_empty() => &w.body,
        _ => return None,
    };
    if !matches!(body.as_slice(),[Stmt::Expr(s)] if s.value.range()==call.range())
        || checker.indexer().comment_ranges().intersects(call.range())
    {
        return None;
    }
    let sem = checker.semantic();
    let suite = if let Some(parent) = sem.current_statements().nth(2) {
        traversal::suite(loop_stmt, parent)?
    } else {
        EnclosingSuite::new(checker.module_body(), loop_stmt.into())?
    };
    if super::assignment(suite.previous_sibling()?)?.0 != name {
        return None;
    }
    let receiver = call.func.as_attribute_expr()?.value.range();
    if any_over_stmt(
        loop_stmt,
        |e| matches!(e,Expr::Name(n) if n.id==name && n.range()!=receiver),
    ) {
        return None;
    }
    let source = checker.source();
    let indent = indentation(source, loop_stmt)?;
    let nl = checker.stylist().line_ending().as_str();
    let append = format!("{name}.append({})", super::render(checker, item));
    let reverse = format!("{nl}{indent}{name}.reverse()");
    Some(Fix::unsafe_edits(
        Edit::range_replacement(append, call.range()),
        [Edit::insertion(reverse, source.line_end(loop_stmt.end()))],
    ))
}
