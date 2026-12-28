use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, Operator, Stmt, StmtFor};
use ruff_python_semantic::{Imported, ScopeKind};
use ruff_source_file::LineRanges;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/counting-loop-without-counter",
    name: "counting-loop-without-counter",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use collections.Counter for loops that count items.",
};

pub fn check<'a>(checker: &mut Checker<'a>, stmt: &'a StmtFor) {
    let Some(dict) = counted_dict(stmt) else {
        return;
    };
    let Some(name) = dict.as_name_expr() else {
        return;
    };
    let name = name.id.as_str();
    let adjacent = super::current_suite(checker)
        .and_then(|suite| suite.previous_sibling())
        .and_then(super::assignment)
        .is_some_and(|(target, value)| target == name && empty_dict(checker, value));
    if !(adjacent
        || (matches!(
            checker.semantic().current_scope().kind,
            ScopeKind::Function(_)
        ) && checker.semantic().current_scope().has(name)
            && checker.all_assignments_match(dict, |e| empty_dict(checker, e))))
    {
        return;
    }
    let items = checker.slice(stmt.iter.as_ref());
    let msg = format!(
        "This loop only counts the items of {items}. Write {name} = collections.Counter(iter({items})) in place of the loop."
    );
    let fix = adjacent.then(|| counter_fix(checker, stmt, name)).flatten();
    checker.report_full(&RULE, RULE.severity, stmt.range(), msg, fix);
}

fn counted_dict(stmt: &StmtFor) -> Option<&Expr> {
    let [Stmt::Assign(assign)] = stmt.body.as_slice() else {
        return None;
    };
    let [Expr::Subscript(target)] = assign.targets.as_slice() else {
        return None;
    };
    let key = &stmt.target.as_name_expr()?.id;
    let add = assign.value.as_bin_op_expr()?;
    let get = add.left.as_call_expr()?;
    let attr = get.func.as_attribute_expr()?;
    let [Expr::Name(arg), default] = get.arguments.args.as_ref() else {
        return None;
    };
    (stmt.orelse.is_empty()
        && target.slice.as_name_expr()?.id == *key
        && arg.id == *key
        && attr.attr.as_str() == "get"
        && attr.value.as_name_expr()?.id == target.value.as_name_expr()?.id
        && get.arguments.keywords.is_empty()
        && add.op == Operator::Add
        && super::integer(&add.right, 1)
        && super::integer(default, 0))
    .then_some(target.value.as_ref())
}

fn empty_dict(checker: &Checker<'_>, value: &Expr) -> bool {
    matches!(value,Expr::Dict(d) if d.items.is_empty())
        || matches!(value,Expr::Call(c) if c.arguments.is_empty() && checker.semantic().match_builtin_expr(&c.func,"dict"))
}

fn counter_fix(checker: &Checker<'_>, stmt: &StmtFor, name: &str) -> Option<Fix> {
    let sem = checker.semantic();
    if stmt.is_async || !sem.has_builtin_binding("iter") || stmt.iter.is_named_expr() {
        return None;
    }
    if let Some(id) = sem.lookup_symbol("Counter").binding_id() {
        let binding = sem.binding(id);
        if binding.as_any_import()?.qualified_name().segments() != ["collections", "Counter"]
            || sem.scopes[binding.scope].get_all("Counter").count() != 1
        {
            return None;
        }
    }
    let import = crate::edits::ensure_from_import(checker, "collections", "Counter");
    let items = super::render(checker, &stmt.iter);
    let mut replacement = format!("{name} = Counter(iter({items}))");
    match checker
        .indexer()
        .comment_ranges()
        .comments_in_range(stmt.range())
    {
        [] => {}
        [comment] if comment.start() < checker.source().line_end(stmt.start()) => {
            replacement.push_str("  ");
            replacement.push_str(checker.slice(*comment));
        }
        _ => return None,
    }
    let edit = Edit::range_replacement(replacement, stmt.range());
    Some(Fix::unsafe_edits(edit, import))
}
