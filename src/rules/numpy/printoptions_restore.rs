use super::{numpy_attr, one_arg, same, suite, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_python_trivia::indentation_at_offset;
use ruff_text_size::Ranged;
use ruff_text_size::TextRange;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/printoptions-restore",
    name: "printoptions-restore",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Scope temporary NumPy print options with a context manager.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let [old] = &*call.arguments.keywords else {
        return;
    };
    if old.arg.is_some() || !call.arguments.args.is_empty() {
        return;
    }
    let Some(func) = numpy_attr(checker, &call.func) else {
        return;
    };
    let fix = context_manager(checker, call, &old.value, checker.slice(&*func.value));
    checker.report_full(
        &RULE,RULE.severity,call.range(),
        "Use NumPy's printoptions context manager to restore the previous settings even if an exception occurs.",
        fix,
    );
}

fn context_manager(
    checker: &Checker<'_>,
    call: &ExprCall,
    old: &Expr,
    np: &str,
) -> Option<ruff_diagnostics::Fix> {
    let semantic = checker.semantic();
    let stmt = semantic.current_statement();
    if !old.is_name_expr() || !matches!(stmt,Stmt::Expr(e) if e.value.range()==call.range()) {
        return None;
    }
    let siblings = suite(checker, stmt, semantic.current_statement_parent())?;
    let pos = siblings.partition_point(|s| s.start() < stmt.start());
    let [.., Stmt::Assign(save), Stmt::Expr(set), Stmt::Assign(text)] = &siblings[..pos] else {
        return None;
    };
    let get = save.value.as_call_expr()?;
    let options = set.value.as_call_expr()?;
    let repr = text.value.as_call_expr()?;
    let member = |c: &ExprCall, name: &str| {
        numpy_attr(checker, &c.func)
            .is_some_and(|a| a.attr.as_str() == name && checker.slice(&*a.value) == np)
    };
    if !matches!(&*save.targets,[target] if same(target,old))
        || !member(get, "get_printoptions")
        || !get.arguments.is_empty()
        || !member(options, "set_printoptions")
        || !matches!(&*text.targets, [Expr::Name(_)])
        || !semantic.match_builtin_expr(&repr.func, "repr")
        || one_arg(repr).is_none()
    {
        return None;
    }
    let indent = indentation_at_offset(set.start(), checker.source())?;
    if indentation_at_offset(text.start(), checker.source())? != indent
        || indentation_at_offset(stmt.start(), checker.source())? != indent
        || siblings
            .next_sibling()
            .is_some_and(|next| indentation_at_offset(next.start(), checker.source()).is_none())
    {
        return None;
    }
    // The template starts at the setter. The saved options may be used again.
    let range = TextRange::new(set.start(), stmt.end());
    let args = checker.slice(&options.arguments);
    let nl = checker.stylist().line_ending().as_str();
    let step = checker.stylist().indentation().as_str();
    let body = checker.slice(text);
    unsafe_replacement(
        checker,
        range,
        format!("with {np}.printoptions{args}:{nl}{indent}{step}{body}"),
    )
}
