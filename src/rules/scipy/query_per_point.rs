use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::Fix;
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Expr, ExprCall, ExprName, Stmt};
use ruff_python_semantic::{BindingKind, ScopeKind};
use ruff_text_size::Ranged;
use ruff_text_size::TextRange;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/query-per-point",
    name: "query-per-point",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Query a KD tree once with all the points.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Expr::Attribute(attr) = &*call.func else {
        return;
    };
    let Some(arg) = call.arguments.args.first() else {
        return;
    };
    let index = match arg {
        Expr::Subscript(sub) => &*sub.slice,
        _ => arg,
    };
    let Expr::Name(index) = index else { return };
    if !loop_variable(checker, index) || !local_tree(checker, &attr.value) {
        return;
    }
    let (span, fix) = array_query(checker, call, arg).unwrap_or((call.range(), None));
    checker.report_full(
        &RULE,
        RULE.severity,
        span,
        "Pass all points to query in one array of shape (n, k) instead of querying the tree once per point.",
        fix,
    );
}

fn local_tree<'a>(checker: &Checker<'a>, tree: &'a Expr) -> bool {
    let Expr::Name(name) = tree else { return false };
    let semantic = checker.semantic();
    let Some(id) = semantic.resolve_name(name) else {
        return false;
    };
    let scope = semantic.binding(id).scope;
    if !matches!(semantic.scopes[scope].kind, ScopeKind::Function(_))
        || semantic
            .current_scope_ids()
            .find(|&id| !matches!(semantic.scopes[id].kind, ScopeKind::Generator { .. }))
            != Some(scope)
    {
        return false;
    }
    checker.all_assignments_match(tree, |rhs| {
        let Expr::Call(constructor) = rhs else {
            return false;
        };
        semantic
            .resolve_qualified_name(&constructor.func)
            .is_some_and(|name| {
                matches!(name.segments(), ["scipy", "spatial", "KDTree" | "cKDTree"])
            })
            && checker.resolves_unambiguously_to_module(&constructor.func, "scipy")
    })
}

fn loop_variable(checker: &Checker<'_>, index: &ExprName) -> bool {
    let semantic = checker.semantic();
    let Some(id) = semantic.resolve_name(index) else {
        return false;
    };
    let binding = semantic.binding(id);
    if !matches!(binding.kind, BindingKind::LoopVar) {
        return false;
    }
    if semantic.current_expressions().any(|expr| {
        let generators = match expr {
            Expr::ListComp(comp) => &comp.generators,
            Expr::Generator(comp) => &comp.generators,
            _ => return false,
        };
        generators
            .iter()
            .any(|g| g.target.range().contains_range(binding.range()))
    }) {
        return true;
    }
    semantic
        .current_statements()
        .take_while(|stmt| !stmt.is_function_def_stmt())
        .any(|stmt| {
            let Stmt::For(f) = stmt else { return false };
            f.target.range().contains_range(binding.range())
                && f.body
                    .iter()
                    .any(|s| s.range().contains_range(index.range()))
        })
}

fn array_query(
    checker: &Checker<'_>,
    call: &ExprCall,
    arg: &Expr,
) -> Option<(TextRange, Option<Fix>)> {
    let Expr::Name(point) = arg else { return None };
    let semantic = checker.semantic();
    let Expr::Subscript(sub) = semantic.current_expression_parent()? else {
        return None;
    };
    if sub.value.range() != call.range() || call.arguments.len() != 1 {
        return None;
    }
    let (array, _, iter) = super::array_comprehension(
        checker,
        semantic.current_expressions().nth(3),
        sub.range(),
        arg,
    )?;
    if super::has_comment(checker, array)
        || any_over_expr(
            &sub.slice,
            |expr| matches!(expr,Expr::Name(n) if n.id==point.id),
        )
    {
        return Some((array.range(), None));
    }
    let mut replacement = checker.slice(sub).to_owned();
    replacement.replace_range(
        (arg.start() - sub.start()).to_usize()..(arg.end() - sub.start()).to_usize(),
        &super::call_arg_slice(checker, iter),
    );
    Some((
        array.range(),
        Some(super::replace_expression(
            checker,
            array.range(),
            replacement,
        )),
    ))
}
