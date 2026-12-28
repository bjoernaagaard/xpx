use super::{linalg, numpy_attr, one_arg, same};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Operator};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/eig-on-symmetric",
    name: "eig-on-symmetric",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use symmetric eigensolvers for symmetric matrices.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let Some(matrix) = one_arg(call) else { return };
    let Some(attr) = linalg(checker, call) else {
        return;
    };
    if symmetric(checker, matrix) {
        let new = if name == "eig" { "eigh" } else { "eigvalsh" };
        checker.report_with_fix(
            &RULE,
            call.range(),
            format!(
                "Use numpy.linalg.{new} for a symmetric matrix. It avoids the general eigensolver."
            ),
            Fix::unsafe_edit(Edit::range_replacement(new.into(), attr.attr.range())),
        );
    }
}

fn transpose(a: &Expr, b: &Expr) -> bool {
    matches!(b, Expr::Attribute(t) if t.attr.as_str() == "T" && same(a, &t.value))
}

fn symmetric(checker: &Checker<'_>, matrix: &Expr) -> bool {
    let (a, b) = match matrix {
        Expr::BinOp(op) if op.op == Operator::Add => return transpose(&op.left, &op.right),
        Expr::BinOp(op) if op.op == Operator::MatMult => (&*op.left, &*op.right),
        Expr::Call(c) if let Some(attr) = numpy_attr(checker, &c.func) => {
            match attr.attr.as_str() {
                "cov" | "corrcoef" => return true,
                "dot"
                    if c.arguments.keywords.is_empty()
                        && let [a, b] = c.arguments.args.as_ref() =>
                {
                    (a, b)
                }
                _ => return false,
            }
        }
        _ => return false,
    };
    transpose(a, b) || transpose(b, a)
}
