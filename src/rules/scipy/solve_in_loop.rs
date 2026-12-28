use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::own_line_indentation;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    Expr, ExprCall, Stmt,
    helpers::{any_over_expr, any_over_stmt},
};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/solve-in-loop",
    name: "solve-in-loop",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Factor a fixed matrix once before solving for several right-hand sides.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, path: &[&str]) {
    let sparse = match path {
        ["sparse", "linalg", "spsolve"] if !matches!(&*call.func,Expr::Name(n) if n.id.as_str()!="spsolve") => {
            true
        }
        ["linalg", "solve"] if call.func.is_attribute_expr() => false,
        _ => return,
    };
    let Some(matrix @ (Expr::Name(_) | Expr::Attribute(_))) = call.arguments.find_positional(0)
    else {
        return;
    };
    let Some(anchor) = loop_anchor(checker, matrix) else {
        return;
    };
    let suggestion = if sparse {
        "scipy.sparse.linalg.splu and reuse its solve method"
    } else {
        "scipy.linalg.lu_factor and reuse the result with lu_solve"
    };
    let fix = factor_once(checker, anchor, call, matrix, sparse);
    let name = checker.slice(matrix);
    checker.report_full(&RULE,RULE.severity,call.range(),
        format!("This call factors {name} on every pass. Factor it once before the loop with {suggestion}."),fix);
}

fn loop_anchor<'a>(checker: &Checker<'a>, matrix: &Expr) -> Option<&'a Stmt> {
    let semantic = checker.semantic();
    let mut comprehension = false;
    for expr in semantic
        .current_expressions()
        .take_while(|e| !e.is_lambda_expr())
    {
        let generators = match expr {
            Expr::ListComp(c) => &c.generators,
            Expr::Generator(c) => &c.generators,
            _ => continue,
        };
        if generators
            .iter()
            .any(|g| any_over_expr(&g.target, |e| super::same(e, matrix)))
        {
            return None;
        }
        comprehension = true;
    }
    let outer = semantic
        .current_statements()
        .take_while(|s| !matches!(s, Stmt::FunctionDef(_) | Stmt::ClassDef(_)))
        .filter(|s| matches!(s, Stmt::For(_) | Stmt::While(_)))
        .last();
    if let Some(stmt) = outer {
        if any_over_stmt(stmt, |e| {
            let writes = match e {
                Expr::Name(n) => n.ctx.is_store(),
                Expr::Attribute(a) => a.ctx.is_store(),
                Expr::Subscript(s) => s.ctx.is_store(),
                _ => false,
            };
            writes && any_over_expr(e, |target| super::same(target, matrix))
        }) {
            return None;
        }
        Some(stmt)
    } else {
        comprehension.then(|| semantic.current_statement())
    }
}

fn factor_once(
    checker: &Checker<'_>,
    anchor: &Stmt,
    call: &ExprCall,
    matrix: &Expr,
    sparse: bool,
) -> Option<Fix> {
    let [_, rhs] = &*call.arguments.args else {
        return None;
    };
    if !call.arguments.keywords.is_empty()
        || !super::rewriteable_call(checker, call)
        || !matrix.is_name_expr()
        || checker
            .semantic()
            .current_expressions()
            .any(|e| matches!(e, Expr::Lambda(_) | Expr::Generator(_)))
        || !matches!(
            anchor,
            Stmt::For(_)
                | Stmt::While(_)
                | Stmt::Assign(_)
                | Stmt::AnnAssign(_)
                | Stmt::Return(_)
                | Stmt::Expr(_)
        )
        || checker
            .semantic()
            .current_scopes()
            .any(ruff_python_semantic::Scope::uses_star_imports)
    {
        return None;
    }
    let lu = ["lu", "factors"].into_iter().find(|name| {
        checker.semantic().is_available(name)
            && !any_over_stmt(
                anchor,
                |e| matches!(e,Expr::Name(n) if n.id.as_str()==*name),
            )
    })?;
    let indent = own_line_indentation(checker, anchor)?;
    let newline = checker.stylist().line_ending().as_str();
    let a = checker.slice(matrix);
    let b = super::argument_text(checker, call, rhs);
    let (factor, solve, import) = if sparse {
        let (splu, import) = super::replacement_name(checker, call, "scipy.sparse.linalg", "splu")?;
        (
            format!("{splu}({a}.tocsc())"),
            format!("{lu}.solve({b})"),
            import,
        )
    } else {
        let module = checker.slice(&*call.func.as_attribute_expr()?.value);
        (
            format!("{module}.lu_factor({a})"),
            format!("{module}.lu_solve({lu}, {b})"),
            None,
        )
    };
    if factor.contains(['\n', '\r']) || import.as_ref().is_some_and(|e| e.start() >= anchor.start())
    {
        return None;
    }
    let setup = Edit::insertion(format!("{lu} = {factor}{newline}{indent}"), anchor.start());
    let replacement = super::call_edit(checker, call.range(), solve);
    Some(Fix::unsafe_edits(
        setup,
        [replacement].into_iter().chain(import),
    ))
}
