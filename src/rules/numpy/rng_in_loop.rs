use super::{numpy_attr, one_arg, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_python_trivia::indentation_at_offset;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/rng-in-loop",
    name: "rng-in-loop",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Reuse a random generator across loop iterations.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(func) = call.func.as_attribute_expr() else {
        return;
    };
    if !call.arguments.is_empty()
        || numpy_attr(checker, &func.value).is_none_or(|a| a.attr.as_str() != "random")
    {
        return;
    }
    let fix = batch(checker, call);
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "default_rng() creates a new generator on every iteration. Create it once before the loop.",
        fix,
    );
}

fn batch(checker: &Checker<'_>, call: &ExprCall) -> Option<ruff_diagnostics::Fix> {
    let sem = checker.semantic();
    let stmt = sem.current_statement();
    let (target, value, operator) = match stmt {
        Stmt::Assign(a) => {
            let [target] = a.targets.as_slice() else {
                return None;
            };
            (target, &*a.value, "=")
        }
        Stmt::AugAssign(a) if a.op == ruff_python_ast::Operator::Add => {
            (&*a.target, &*a.value, "+=")
        }
        _ => return None,
    };
    let output = target.as_name_expr()?.id.as_str();
    let comp = value.as_list_comp_expr()?;
    let [g] = comp.generators.as_slice() else {
        return None;
    };
    let iter = g.iter.as_call_expr()?;
    let count = one_arg(iter)?;
    if g.is_async
        || !g.ifs.is_empty()
        || !matches!(&g.target,Expr::Name(n) if n.id=="_")
        || !sem.match_builtin_expr(&iter.func, "range")
        || !matches!(count, Expr::Name(_) | Expr::NumberLiteral(_))
    {
        return None;
    }
    let draw = comp.elt.as_call_expr()?;
    let func = draw.func.as_attribute_expr()?;
    if func.value.range() != call.range()
        || !draw.arguments.is_empty()
        || !matches!(
            func.attr.as_str(),
            "random" | "normal" | "standard_normal" | "uniform" | "exponential"
        )
    {
        return None;
    }
    let rng = ["rng", "draw_rng"]
        .into_iter()
        .find(|n| sem.is_available(n))?;
    let indent = indentation_at_offset(stmt.start(), checker.source())?;
    let nl = checker.stylist().line_ending().as_str();
    let suffix = if operator == "+=" { ".tolist()" } else { "" };
    let text = format!(
        "{rng} = {}{nl}{indent}{output} {operator} {rng}.{}(size={}){suffix}",
        checker.slice(call),
        func.attr,
        checker.slice(count)
    );
    unsafe_replacement(checker, stmt, text)
}
