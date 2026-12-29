use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/einsum-optimize",
    name: "einsum-optimize",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Choose a contraction order for chained or row-wise einsum products.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use ruff_text_size::Ranged;

    use crate::rules::numpy::{
        argument_range, exact_shape, has_comment, numpy_edit, numpy_evidence, same,
        verified_numpy_attr,
    };
    use crate::types::provenance::has_star_or_kw_spread;
    use crate::types::{ArrayDtype, ValueKind, array_facts};
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{Expr, ExprCall};

    pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
        let [spec, a, b, last, rest @ ..] = &*call.arguments.args else {
            return;
        };
        let subscripts = match spec {
            Expr::StringLiteral(s) => s.value.to_str(),
            Expr::BytesLiteral(s) => {
                let Some(literal) = s.as_single_part_bytestring() else {
                    return;
                };
                let Ok(s) = std::str::from_utf8(&literal.value) else {
                    return;
                };
                s
            }
            _ => return,
        };
        if call.arguments.find_keyword("optimize").is_some()
            || has_star_or_kw_spread(&call.arguments)
        {
            return;
        }
        let Some(attr) = verified_numpy_attr(checker, call) else {
            return;
        };
        if subscripts == "ij,jk,ik->i" {
            if rest.is_empty()
                && call.arguments.keywords.is_empty()
                && a.is_name_expr()
                && b.is_name_expr()
                && same(a, last)
            {
                quadratic(checker, call, checker.slice(&*attr.value), a, b);
            }
            return;
        }
        let Some((inputs, output)) = subscripts.split_once("->") else {
            return;
        };
        let matrix = |term: &str| term.len() == 2 && term.bytes().all(|b| b.is_ascii_lowercase());
        if !matrix(output)
            || !inputs.split(',').all(matrix)
            || inputs.split(',').count() != call.arguments.args.len() - 1
        {
            return;
        }
        let mut diagnostic = checker.diagnostic(&RULE, call.range(),
            "Choose a contraction order with optimize=True instead of iterating over all indices at once.");
        diagnostic.evidence.push(numpy_evidence(
            &*call.func,
            "numpy.einsum with a chain of matrix subscripts",
        ));
        if !has_comment(checker, call) && !crate::edits::in_f_string(checker) {
            let at = call.arguments.keywords.last().map_or_else(
                || argument_range(checker, rest.last().unwrap_or(last), &call.arguments).end(),
                Ranged::end,
            );
            diagnostic.fix = Some(Fix::unsafe_edit(Edit::insertion(
                ", optimize=True".into(),
                at,
            )));
        }
        checker.emit(diagnostic);
    }

    fn quadratic<'a>(
        checker: &mut Checker<'a>,
        call: &'a ExprCall,
        np: &str,
        a: &'a Expr,
        b: &'a Expr,
    ) {
        let Some(facts) = checker.facts() else {
            return;
        };
        let mut diagnostic = checker.diagnostic(
            &RULE,
            call.range(),
            "Use matrix multiplication and a row sum for this row-wise quadratic form.",
        );
        for arg in [a, b] {
            let array = array_facts(facts, arg);
            if array.kind != ValueKind::Array
                || array.dtype != ArrayDtype::RealFloat
                || array.ndim.is_some_and(|rank| rank != 2)
            {
                return;
            }
            diagnostic
                .evidence
                .push(numpy_evidence(arg, "Real floating-point NumPy array"));
        }
        let exact = matches!((exact_shape(checker,a).as_deref(), exact_shape(checker,b).as_deref()),
            (Some([_,n]), Some([rows,cols])) if n == rows && n == cols);
        let (a, b) = (checker.slice(a), checker.slice(b));
        diagnostic.fix = numpy_edit(
            checker,
            call.range(),
            format!("{np}.sum(({a} @ {b}) * {a}, axis=1)"),
            exact,
        );
        checker.emit(diagnostic);
    }
}
