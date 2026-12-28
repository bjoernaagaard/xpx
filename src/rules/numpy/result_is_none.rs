use super::{numpy_attr, same, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall, Number, Stmt};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/result-is-none",
    name: "result-is-none",
    pack: Pack::Numpy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid assigning or returning the result of an in-place operation.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let stmt = checker.semantic().current_statement();
    let target = match stmt {
        Stmt::Assign(a) if a.value.range() == call.range() => {
            let [x @ (Expr::Name(_) | Expr::Subscript(_) | Expr::Attribute(_))] =
                a.targets.as_slice()
            else {
                return;
            };
            Some(x)
        }
        Stmt::Return(r)
            if r.value
                .as_deref()
                .is_some_and(|v| v.range() == call.range()) =>
        {
            None
        }
        _ => return,
    };
    let Some(func) = call.func.as_attribute_expr() else {
        return;
    };
    let receiver = &*func.value;
    let args = &call.arguments;
    let first = args.find_positional(0);
    let overwrites = |e: &Expr| target.is_some_and(|t| same(t, e));
    let array_method = || {
        numpy_attr(checker, &call.func).is_none()
            && !matches!(checker.slice(receiver), "np" | "numpy")
    };
    let fixable = match name {
        "sort"
            if array_method()
                && args.args.first().is_none_or(|x| {
                    matches!(x, Expr::UnaryOp(_))
                        || matches!(x,Expr::NumberLiteral(n) if matches!(n.value,Number::Int(_)))
                }) =>
        {
            overwrites(receiver)
        }
        "fill" if array_method() && overwrites(receiver) && args.len() == 1 => true,
        "fill_diagonal" | "copyto" | "put" | "place" | "putmask" | "put_along_axis"
            if numpy_attr(checker, &call.func).is_some() =>
        {
            first.is_some_and(overwrites)
        }
        "shuffle" | "at"
            if numpy_attr(checker, receiver)
                .is_some_and(|a| name == "at" || a.attr.as_str() == "random") =>
        {
            first.is_some_and(overwrites)
        }
        "shuffle" if first.is_some_and(overwrites) && generator(checker.slice(receiver)) => true,
        _ => return,
    };
    let fix = if fixable {
        unsafe_replacement(checker, stmt, checker.slice(call).to_owned())
    } else {
        None
    };
    checker.report_full(&RULE,RULE.severity,stmt.range(),format!("{name} modifies its input in place and returns None. Call it on its own line and use the modified array."),fix);
}

fn generator(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(lower.as_str(), "random" | "rs")
        || lower.contains("rng")
        || lower.contains("random_state")
}
