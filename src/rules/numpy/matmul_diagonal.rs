use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/matmul-diagonal",
    name: "matmul-diagonal",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Avoid computing a full matrix product or allocating a diagonal matrix.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use ruff_diagnostics::Fix;
    use ruff_python_ast::{Expr, ExprAttribute, ExprBinOp, ExprCall, Operator};
    use ruff_text_size::Ranged;

    use super::RULE;
    use crate::checker::Checker;
    use crate::diagnostic::{Evidence, Fact};
    use crate::edits::{expression_edit, in_debug_field, in_f_string};
    use crate::rules::numpy::{grouped_operand, has_comment, numpy_attr, one_arg, same};
    use crate::types::{
        DiagonalSide, ShapeCompatibility, TypeEvidence, array_facts, diagonal_product_evidence,
    };

    pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, attr: &'a ExprAttribute) {
        let Some(arg) = one_arg(call) else { return };
        let name = attr.attr.as_str();
        let product = checker
            .semantic()
            .current_expression_parent()
            .and_then(Expr::as_bin_op_expr)
            .filter(|op| name == "diag" && op.op == Operator::MatMult);
        if product.is_none() && !matches!(arg, Expr::BinOp(_) | Expr::Call(_)) {
            return;
        }
        let Some(facts) = checker.facts() else { return };
        if numpy_attr(checker, &call.func).is_none()
            || facts
                .provider()
                .library_member(&call.func, "numpy")
                .as_deref()
                != Some(name)
        {
            return;
        }
        if let Some(product) = product
            && broadcast(checker, product, call, arg)
        {
            return;
        }
        if let Some((left, right)) = operands(checker, attr, arg)
            && let Some(facts) = checker.facts()
            && [left, right].into_iter().all(|operand| {
                array_facts(facts, operand)
                    .ndim
                    .is_none_or(|rank| rank == 2)
            })
        {
            contract(checker, call, attr, left, right);
        }
    }

    fn operands<'a>(
        checker: &Checker<'_>,
        attr: &ExprAttribute,
        arg: &'a Expr,
    ) -> Option<(&'a Expr, &'a Expr)> {
        match arg {
            Expr::BinOp(op) if op.op == Operator::MatMult => Some((&op.left, &op.right)),
            Expr::Call(dot)
                if attr.attr.as_str() != "diagonal" && dot.arguments.keywords.is_empty() =>
            {
                let func = numpy_attr(checker, &dot.func)?;
                let [left, right] = dot.arguments.args.as_ref() else {
                    return None;
                };
                (func.attr.as_str() == "dot"
                    && same(&func.value, &attr.value)
                    && checker
                        .facts()?
                        .provider()
                        .library_member(&dot.func, "numpy")
                        .as_deref()
                        == Some("dot")
                    && !left.is_starred_expr()
                    && !right.is_starred_expr())
                .then_some((left, right))
            }
            _ => None,
        }
    }

    // These variants are structural. Only the NumPy callee is proven. In particular,
    // a contraction can change rounding or fail for non-square products.
    fn contract(
        checker: &mut Checker<'_>,
        call: &ExprCall,
        attr: &ExprAttribute,
        left: &Expr,
        right: &Expr,
    ) {
        let (subscripts, rhs) = match right {
            _ if attr.attr.as_str() == "trace" => ("ij,ji->", right),
            Expr::Attribute(t) if t.attr.as_str() == "T" => ("ij,ij->i", &*t.value),
            _ => ("ij,ji->i", right),
        };
        let np = checker.slice(&*attr.value);
        let text = format!(
            "{np}.einsum(\"{subscripts}\", {}, {})",
            grouped_operand(checker, left, left.range()),
            grouped_operand(checker, rhs, rhs.range())
        );
        let mut diagnostic = checker.diagnostic(&RULE, call.range(),
            format!("This computes the whole product to read its diagonal. For compatible matrices, use {text}."));
        let callee = TypeEvidence::matched_with(
            vec![],
            Some(format!("numpy.{}", attr.attr)),
            Some("Resolved NumPy call on a matrix product. Operand shapes and rounding are unchecked.".into()),
        );
        diagnostic
            .evidence
            .push(Evidence::new(call.func.range(), Fact::Type(callee)));
        if !has_comment(checker, call) && !in_f_string(checker) {
            diagnostic.fix = Some(Fix::unsafe_edit(expression_edit(
                checker,
                call.range(),
                text,
            )));
        }
        checker.emit(diagnostic);
    }

    fn broadcast<'a>(
        checker: &mut Checker<'a>,
        product: &'a ExprBinOp,
        call: &ExprCall,
        vector: &'a Expr,
    ) -> bool {
        let Some(facts) = checker.facts() else {
            return false;
        };
        let (matrix, side) = if product.left.range() == call.range() {
            (&*product.right, DiagonalSide::Left)
        } else {
            (&*product.left, DiagonalSide::Right)
        };
        // Both children of diag(u) @ diag(v) visit the same product. Prefer
        // scaling columns when either rewrite applies.
        if side == DiagonalSide::Left
            && let Expr::Call(rhs) = matrix
            && let Some(other) = one_arg(rhs)
            && numpy_attr(checker, &rhs.func).is_some_and(|attr| attr.attr.as_str() == "diag")
            && diagonal_product_evidence(facts, &product.left, other, DiagonalSide::Right)
                .operands_match
        {
            return false;
        }
        let proof = diagonal_product_evidence(facts, matrix, vector, side);
        if !proof.operands_match || proof.shape == ShapeCompatibility::Incompatible {
            return false;
        }
        let a = grouped_operand(checker, matrix, matrix.range());
        let v = grouped_operand(checker, vector, vector.range());
        let replacement = match side {
            DiagonalSide::Left if v.contains(['\n', '\r']) => format!("({v})[:, None] * {a}"),
            DiagonalSide::Left => format!("{v}[:, None] * {a}"),
            DiagonalSide::Right => format!("{a} * {v}"),
        };
        let mut diagnostic = checker.diagnostic(&RULE, product.range(),
            format!("Multiplying by a diagonal matrix allocates an n-by-n array. Consider broadcasting with {replacement}."));
        for (expr, rank) in [(matrix, 2), (vector, 1)] {
            diagnostic.evidence.push(Evidence::new(
                expr.range(),
                Fact::Type(TypeEvidence::matched_with(
                    vec![],
                    Some(format!("{rank}-D real floating-point NumPy array")),
                    Some("Pure operand inferred from array facts".into()),
                )),
            ));
        }
        let postponed =
            checker.semantic().in_annotation() && checker.semantic().future_annotations_or_stub();
        if proof.is_value_preserving()
            && !postponed
            && !facts.has_numpy_member_assignment()
            && !has_comment(checker, product)
            && !in_debug_field(checker, product.range())
        {
            diagnostic.fix = Some(Fix::safe_edit(expression_edit(
                checker,
                product.range(),
                replacement,
            )));
        }
        checker.emit(diagnostic);
        true
    }
}
