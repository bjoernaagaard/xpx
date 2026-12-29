use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/where-shortcut",
    name: "where-shortcut",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Avoid redundant selection and index arrays for boolean masks.",
};

#[cfg(feature = "typed")]
pub use typed::{check, check_positions};

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use ruff_text_size::Ranged;

    use crate::rules::numpy::{
        elementwise_comparison, grouped_operand, numpy_edit, numpy_evidence, one_arg, same,
        verified_numpy_attr,
    };
    use crate::types::{ArrayDtype, ValueKind, array_facts};
    use ruff_python_ast::{CmpOp, Expr, ExprCall, ExprSubscript};

    pub fn check_positions(checker: &mut Checker<'_>, sub: &ExprSubscript) {
        let Expr::Compare(condition) = &*sub.slice else {
            return;
        };
        let Some(call) = sub.value.as_call_expr() else {
            return;
        };
        let Some(size) = one_arg(call) else {
            return;
        };
        let length = match size {
            Expr::Call(c) => {
                checker.semantic().match_builtin_expr(&c.func, "len") && one_arg(c).is_some()
            }
            Expr::Attribute(a) => a.attr.as_str() == "size",
            Expr::Subscript(s) => {
                checker.slice(&*s.slice) == "0"
                    && s.value
                        .as_attribute_expr()
                        .is_some_and(|a| a.attr.as_str() == "shape")
            }
            _ => false,
        };
        if !length || !elementwise_comparison(condition) {
            return;
        }
        let Some(attr) = verified_numpy_attr(checker, call).filter(|a| a.attr.as_str() == "arange")
        else {
            return;
        };
        let np = checker.slice(&*attr.value);
        let mut diagnostic = checker.diagnostic(
            &RULE,
            sub.range(),
            format!("Use {np}.flatnonzero to select positions without building every index."),
        );
        diagnostic.evidence.push(numpy_evidence(
            &*call.func,
            "numpy.arange indexed by a comparison",
        ));
        diagnostic.fix = numpy_edit(
            checker,
            sub.range(),
            format!("{np}.flatnonzero({})", checker.slice(condition)),
            false,
        );
        checker.emit(diagnostic);
    }

    pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
        let [condition, yes, no] = &*call.arguments.args else {
            return;
        };
        if !call.arguments.keywords.is_empty()
            || call.arguments.args.iter().any(Expr::is_starred_expr)
        {
            return;
        }
        let Some(attr) = verified_numpy_attr(checker, call) else {
            return;
        };
        let np = checker.slice(&*attr.value);
        let mask = checker.slice(condition);
        let mut evidence = numpy_evidence(
            &*call.func,
            "numpy.where with comparison and literal branches",
        );
        let mut exact = false;
        let replacement = match (checker.slice(yes), checker.slice(no)) {
            ("True", "False") if condition.is_compare_expr() => format!("{np}.asarray({mask})"),
            ("1", "0")
                if condition.is_compare_expr() && checker.semantic().has_builtin_binding("int") =>
            {
                format!("{np}.asarray({mask}, dtype=int)")
            }
            ("1.0", "0.0") | ("0.0", "1.0") => {
                let Some(facts) = checker.facts() else {
                    return;
                };
                let array = array_facts(facts, condition);
                let inverse = checker.slice(yes) == "0.0";
                if array.dtype != ArrayDtype::Bool
                    || !matches!(array.kind, ValueKind::Array | ValueKind::Scalar)
                    || (inverse && array.kind != ValueKind::Array)
                {
                    return;
                }
                evidence = numpy_evidence(
                    condition,
                    "Boolean condition inferred from dtype or comparison",
                );
                // A direct vector of bool literals has no subclass, view or layout ambiguity.
                exact = condition.is_boolean_literal_expr() || literal_mask(checker, condition);
                let argument = if inverse {
                    format!(
                        "~{}",
                        grouped_operand(checker, condition, condition.range())
                    )
                } else {
                    grouped_operand(checker, condition, condition.range())
                };
                format!("{np}.asarray({argument}, dtype={np}.float64)")
            }
            _ => {
                let Expr::Compare(compare) = condition else {
                    return;
                };
                let ([op], [x, threshold]) = (&*compare.ops, &*compare.operands) else {
                    return;
                };
                let w = match op {
                    CmpOp::Gt | CmpOp::GtE if same(x, yes) => no,
                    CmpOp::Lt | CmpOp::LtE if same(x, no) => yes,
                    _ => return,
                };
                if ![threshold, w].into_iter().all(|e| {
                    let s = checker.slice(e);
                    s == "0"
                        || s.strip_prefix("0.")
                            .is_some_and(|rest| rest.bytes().all(|b| b == b'0'))
                }) {
                    return;
                }
                let x = grouped_operand(checker, x, x.range());
                format!("{np}.maximum({x}, {})", checker.slice(w))
            }
        };
        let mut diagnostic = checker.diagnostic(
            &RULE,
            call.range(),
            format!("Avoid the extra selection with {replacement}."),
        );
        diagnostic.evidence.push(evidence);
        diagnostic.fix = numpy_edit(checker, call.range(), replacement, exact);
        checker.emit(diagnostic);
    }

    fn literal_mask(checker: &Checker<'_>, condition: &Expr) -> bool {
        let Expr::Call(call) = condition else {
            return false;
        };
        let Some(Expr::List(list)) = one_arg(call) else {
            return false;
        };
        !list.elts.is_empty()
            && list.elts.iter().all(Expr::is_boolean_literal_expr)
            && verified_numpy_attr(checker, call).is_some_and(|a| a.attr.as_str() == "array")
    }
}
