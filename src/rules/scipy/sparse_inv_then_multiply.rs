use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall, Operator, token::parenthesized_range};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/sparse-inv-then-multiply",
    name: "sparse-inv-then-multiply",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Solve the sparse system directly instead of forming its inverse.",
};

pub fn check(checker: &mut Checker<'_>, expr: &Expr) {
    let (left, b) = match expr {
        Expr::BinOp(bin) if bin.op == Operator::MatMult => {
            let range = parenthesized_range((&*bin.right).into(), bin.into(), checker.tokens())
                .unwrap_or_else(|| bin.right.range());
            (&*bin.left, checker.slice(range))
        }
        Expr::Call(dot) => {
            let Expr::Attribute(attr) = &*dot.func else {
                return;
            };
            if attr.attr.as_str() != "dot" {
                return;
            }
            let Some(b) = single_argument(checker, dot) else {
                return;
            };
            (&*attr.value, b)
        }
        _ => return,
    };
    let Expr::Call(inv) = left else { return };
    let Some(a) = single_argument(checker, inv) else {
        return;
    };
    if matches!(&*inv.func,Expr::Name(n) if n.id.as_str()!="inv")
        || !checker
            .semantic()
            .matches_qualified_name(&inv.func, &["scipy", "sparse", "linalg", "inv"])
        || !checker.resolves_unambiguously_to_module(&inv.func, "scipy")
    {
        return;
    }
    let comment = super::has_comment(checker, expr);
    if comment && inv.func.is_attribute_expr() {
        return;
    }
    let fix = if comment {
        None
    } else {
        super::existing_replacement(checker, inv, "scipy.sparse.linalg", "spsolve").map(|solve| {
            Fix::unsafe_edit(super::call_edit(
                checker,
                expr.range(),
                format!("{solve}({a}, {b})"),
            ))
        })
    };
    checker.report_full(
        &RULE, RULE.severity, expr.range(),
        format!("The inverse of a sparse matrix is often dense. Solve the system directly with scipy.sparse.linalg.spsolve({a}, {b})."),
        fix,
    );
}

fn single_argument<'a>(checker: &Checker<'a>, call: &ExprCall) -> Option<&'a str> {
    let [arg] = &*call.arguments.args else {
        return None;
    };
    (call.arguments.keywords.is_empty() && !matches!(arg, Expr::Starred(_) | Expr::Generator(_)))
        .then(|| super::argument_text(checker, call, arg))
}
