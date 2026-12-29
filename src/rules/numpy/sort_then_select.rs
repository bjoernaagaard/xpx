use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/sort-then-select",
    name: "sort-then-select",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Avoid sorting an entire array to select a few elements.",
};

#[cfg(feature = "typed")]
pub use typed::{check, check_ranks};

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use ruff_text_size::Ranged;

    use crate::rules::numpy::{
        exact_shape, grouped_operand, minus_one, numpy_edit, numpy_evidence, one_arg, same,
        verified_numpy_attr,
    };
    use crate::types::{ValueKind, array_facts};
    use ruff_python_ast::{BoolOp, CmpOp, Expr, ExprCall, ExprSubscript, Stmt, UnaryOp};

    pub fn check_ranks(checker: &mut Checker<'_>, call: &ExprCall) {
        let Some(inner) = one_arg(call).and_then(Expr::as_call_expr) else {
            return;
        };
        if one_arg(inner).is_none()
            || verified_numpy_attr(checker, call).is_none()
            || verified_numpy_attr(checker, inner)
                .is_none_or(|attr| attr.attr.as_str() != "argsort")
        {
            return;
        }
        let mut diagnostic = checker.diagnostic(&RULE, call.range(),
            "Sorting twice to rank values builds a second permutation. Assign arange(order.size) to ranks[order] instead.");
        diagnostic
            .evidence
            .push(numpy_evidence(&*call.func, "Nested numpy.argsort calls"));
        checker.emit(diagnostic);
    }

    pub fn check<'a>(checker: &mut Checker<'a>, sub: &'a ExprSubscript) {
        if let Expr::Call(indices) = &*sub.slice
            && one_arg(indices).is_some_and(|x| same(x, &sub.value))
            && let Some(attr) =
                verified_numpy_attr(checker, indices).filter(|a| a.attr.as_str() == "argsort")
        {
            let np = checker.slice(&*attr.value);
            let x = grouped_operand(checker, &sub.value, sub.value.range());
            let mut diagnostic = checker.diagnostic(
                &RULE,
                sub.range(),
                "Use numpy.sort instead of gathering values by their own argsort.",
            );
            diagnostic.evidence.push(numpy_evidence(
                &*indices.func,
                "numpy.argsort of the indexed expression",
            ));
            diagnostic.fix = numpy_edit(checker, sub.range(), format!("{np}.sort({x})"), false);
            checker.emit(diagnostic);
            return;
        }
        let (base, index, reversed) = match &*sub.value {
            Expr::Subscript(inner)
                if reverse(checker, &inner.slice) && tail(&sub.slice).is_none() =>
            {
                (&*inner.value, &*sub.slice, true)
            }
            Expr::Subscript(inner)
                if reverse(checker, &sub.slice) && tail(&inner.slice).is_some() =>
            {
                (&*inner.value, &*inner.slice, true)
            }
            _ => (&*sub.value, &*sub.slice, false),
        };
        let Some(call) = base.as_call_expr() else {
            return;
        };
        let Some(x) = one_arg(call) else {
            return;
        };
        let Some(attr) = call
            .func
            .as_attribute_expr()
            .filter(|a| matches!(a.attr.as_str(), "sort" | "argsort"))
        else {
            return;
        };
        let indices = attr.attr.as_str() == "argsort";
        if verified_numpy_attr(checker, call).is_none() {
            return;
        }
        let np = checker.slice(&*attr.value);
        let value = grouped_operand(checker, x, x.range());
        let mut exact = false;
        let mut evidence = numpy_evidence(
            &*call.func,
            format!("numpy.{} with default axis", attr.attr),
        );
        let (message, replacement) = if index.is_slice_expr() {
            let Some(selection) = slice_selection(checker, index, attr, &value, reversed) else {
                return;
            };
            selection
        } else if reversed {
            return;
        } else if checker.slice(index) == "0" || minus_one(checker, index) {
            let method = match (indices, minus_one(checker, index)) {
                (false, false) => "min",
                (false, true) => "max",
                (true, false) => "argmin",
                (true, true) => "argmax",
            };
            (
                format!("Use {np}.{method} instead of sorting every value."),
                Some(format!("{np}.{method}({value})")),
            )
        } else {
            if indices {
                return;
            }
            let Some(needed) = required_length(checker, index) else {
                return;
            };
            let Some(guard) = guarded_vector(checker, x, needed) else {
                return;
            };
            evidence = numpy_evidence(
                guard,
                format!("1-D NumPy array guarded for at least {needed} elements"),
            );
            exact = exact_shape(checker, x)
                .is_some_and(|shape| matches!(shape.as_slice(), [n] if *n >= needed));
            let k = checker.slice(index);
            (
                format!("Use {np}.partition to read position {k} without a full sort."),
                Some(format!("{np}.partition({value}, {k})[{k}]")),
            )
        };
        let mut diagnostic = checker.diagnostic(&RULE, sub.range(), message);
        diagnostic.evidence.push(evidence);
        diagnostic.fix = replacement.and_then(|text| numpy_edit(checker, sub.range(), text, exact));
        checker.emit(diagnostic);
    }

    fn slice_selection(
        checker: &Checker<'_>,
        index: &Expr,
        attr: &ruff_python_ast::ExprAttribute,
        value: &str,
        reversed: bool,
    ) -> Option<(String, Option<String>)> {
        let slice = index.as_slice_expr()?;
        let np = checker.slice(&*attr.value);
        let indices = attr.attr.as_str() == "argsort";
        let first = (slice.lower.is_none() && slice.step.is_none())
            .then_some(slice.upper.as_deref())
            .flatten();
        let k = first
            .or_else(|| tail(index))
            .and_then(|k| decimal(checker, k))
            .filter(|&k| (1..100).contains(&k))?;
        let largest = reversed || first.is_none();
        if indices {
            if !reversed
                && largest
                && checker
                    .semantic()
                    .current_expression_parent()
                    .and_then(Expr::as_subscript_expr)
                    .is_some_and(|s| reverse(checker, &s.slice))
            {
                return None;
            }
            let which = if largest { "largest" } else { "smallest" };
            Some((
                format!(
                    "Use {np}.argpartition and sort the selected indices to find the {k} {which} positions."
                ),
                None,
            ))
        } else {
            if reversed && first.is_none() {
                return None;
            }
            let (pivot, part) = if largest {
                (format!("-{k}"), format!("-{k}:"))
            } else {
                (k.to_string(), format!(":{k}"))
            };
            let order = if reversed { "[::-1]" } else { "" };
            Some((
                format!("Partition before sorting the selected {k} values."),
                Some(format!(
                    "{np}.sort({np}.partition({value}, {pivot})[{part}]){order}"
                )),
            ))
        }
    }

    fn reverse(checker: &Checker<'_>, expr: &Expr) -> bool {
        matches!(expr,Expr::Slice(s) if s.lower.is_none() && s.upper.is_none() && s.step.as_deref().is_some_and(|step| minus_one(checker,step)))
    }

    fn tail(expr: &Expr) -> Option<&Expr> {
        let slice = expr.as_slice_expr()?;
        let lower = slice.lower.as_deref()?.as_unary_op_expr()?;
        (slice.upper.is_none() && slice.step.is_none() && lower.op == UnaryOp::USub)
            .then_some(&lower.operand)
    }

    fn decimal(checker: &Checker<'_>, expr: &Expr) -> Option<u64> {
        if !checker.slice(expr).bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        expr.as_number_literal_expr()?.value.as_int()?.as_u64()
    }

    fn required_length(checker: &Checker<'_>, index: &Expr) -> Option<u64> {
        if let Expr::UnaryOp(op) = index {
            // The negative guarded variant only accepts leading digits 2 through 9.
            if op.op != UnaryOp::USub
                || !checker
                    .slice(&*op.operand)
                    .starts_with(['2', '3', '4', '5', '6', '7', '8', '9'])
            {
                return None;
            }
            decimal(checker, &op.operand)
        } else {
            decimal(checker, index)?.checked_add(1)
        }
    }

    fn guarded_vector<'a>(checker: &Checker<'a>, x: &'a Expr, needed: u64) -> Option<&'a Stmt> {
        let facts = checker.facts()?;
        let name = x.as_name_expr()?;
        let definitions = facts.local_definitions(name)?;
        let array = array_facts(facts, x);
        if !(array.kind == ValueKind::Array
            || (facts.nominal_instance(x, "numpy", "ndarray")
                && !facts.provider().is_shadowed("numpy")))
            || array.ndim.is_some_and(|n| n != 1)
            || facts.may_be_reshaped(name)
        {
            return None;
        }
        let mut vector = array.ndim == Some(1);
        let mut length = None;
        for guard in facts.dominating_guards(x.range()) {
            let (test, holds) = match guard {
                Stmt::Assert(s) => (&*s.test, true),
                Stmt::If(s) if matches!(s.body.last(), Some(Stmt::Raise(_) | Stmt::Return(_))) => {
                    (&*s.test, false)
                }
                _ => continue,
            };
            let terms = match test {
                Expr::BoolOp(op) if op.op == if holds { BoolOp::And } else { BoolOp::Or } => {
                    op.values.as_slice()
                }
                _ => std::slice::from_ref(test),
            };
            for term in terms {
                let Expr::Compare(compare) = term else {
                    continue;
                };
                let ([op], [Expr::Attribute(attr), rhs]) = (&*compare.ops, &*compare.operands)
                else {
                    continue;
                };
                let Some(base) = attr.value.as_name_expr() else {
                    continue;
                };
                if base.id != name.id
                    || facts.local_definitions(base).as_ref() != Some(&definitions)
                    || facts.rebinds_between(&definitions, term.range(), x.range())
                {
                    continue;
                }
                let Some(n) = decimal(checker, rhs) else {
                    continue;
                };
                match (attr.attr.as_str(), op, holds) {
                    ("ndim", CmpOp::Eq, true) | ("ndim", CmpOp::NotEq, false) if n == 1 => {
                        vector = true;
                    }
                    ("size", CmpOp::GtE, true) | ("size", CmpOp::Lt, false) if n >= needed => {
                        length = Some(guard);
                    }
                    ("size", CmpOp::Gt, true) | ("size", CmpOp::LtE, false) if n >= needed - 1 => {
                        length = Some(guard);
                    }
                    _ => {}
                }
            }
        }
        vector.then_some(length).flatten()
    }
}
