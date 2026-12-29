use super::{dimension, local_leaf};
use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::pandas::lists_every_argument;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprBinOp, token::TokenKind};
use ruff_text_size::{Ranged, TextRange};

pub static RULE: RuleMeta = RuleMeta {
    id: "cvxpy/star-matmul",
    name: "star-matmul",
    pack: Pack::Cvxpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use @ for CVXPY matrix multiplication or cvxpy.multiply for elementwise multiplication.",
};

pub fn check<'a>(checker: &mut Checker<'a>, product: &'a ExprBinOp) {
    let Some((_, cols)) = shape(checker, &product.left) else {
        return;
    };
    let Some((rows, _)) = shape(checker, &product.right) else {
        return;
    };
    if cols != rows {
        return;
    }
    let between = TextRange::new(product.left.end(), product.right.start());
    let fix = checker
        .tokens()
        .in_range(between)
        .iter()
        .find(|t| t.kind() == TokenKind::Star)
        .map(|t| Fix::unsafe_edit(Edit::range_replacement("@".into(), t.range())));
    checker.report_fact(
        &RULE,
        product.range(),
        RULE.summary,
        fix,
        Evidence::note(
            checker.receiver_origin(&product.left),
            "CVXPY operand has the same inner dimension as the right operand",
        ),
    );
}

fn shape<'a>(checker: &Checker<'a>, operand: &'a Expr) -> Option<(u64, u64)> {
    let ("Variable" | "Parameter", ctor) = local_leaf(checker, operand)? else {
        return None;
    };
    if !lists_every_argument(&ctor.arguments) {
        return None;
    }
    let shape = ctor.arguments.find_argument_value("shape", 0)?;
    let (first, last) = match shape {
        Expr::Tuple(t) => match t.elts.as_slice() {
            [n] => (n, n),
            [rows, cols] => (rows, cols),
            _ => return None,
        },
        n => (n, n),
    };
    let rows = dimension(first)?;
    let cols = dimension(last)?;
    (rows > 1 && cols > 1).then_some((rows, cols))
}
