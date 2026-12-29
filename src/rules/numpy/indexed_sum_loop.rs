use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/indexed-sum-loop",
    name: "indexed-sum-loop",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Gather indexed elements before summing instead of looping in Python.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use ruff_text_size::Ranged;

    use crate::edits::{ImportTarget, expression_edit, resolve_import};
    use crate::rules::numpy::{grouped_operand, has_comment, numpy_evidence, one_arg, same};
    use crate::types::{ArrayDtype, ArrayFacts, FileFacts, ValueKind, array_facts};
    use ruff_diagnostics::Fix;
    use ruff_python_ast::{Expr, ExprCall};

    pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
        let Some(Expr::Generator(generator)) = one_arg(call) else {
            return;
        };
        let [comp] = generator.generators.as_slice() else {
            return;
        };
        if !comp.target.is_name_expr()
            || comp.is_async
            || !comp.ifs.is_empty()
            || !checker.semantic().match_builtin_expr(&call.func, "sum")
        {
            return;
        }
        let Expr::Call(range) = &comp.iter else {
            return;
        };
        if !checker.semantic().match_builtin_expr(&range.func, "range") {
            return;
        }
        let Some(n) = one_arg(range) else {
            return;
        };
        let (element, suffix) = match &*generator.elt {
            Expr::Call(item) if item.arguments.is_empty() => {
                let Some(attr) = item
                    .func
                    .as_attribute_expr()
                    .filter(|a| a.attr.as_str() == "item")
                else {
                    return;
                };
                (&*attr.value, ".item()")
            }
            expr => (expr, ""),
        };
        let Expr::Subscript(entry) = element else {
            return;
        };
        let Expr::Tuple(pair) = &*entry.slice else {
            return;
        };
        let [row, Expr::Subscript(col)] = pair.elts.as_slice() else {
            return;
        };
        if !same(row, &comp.target) || !same(&col.slice, &comp.target) {
            return;
        }
        let (mat, idx) = (&*entry.value, &*col.value);
        let Some(facts) = checker.facts() else {
            return;
        };
        let matrix = captured(facts, mat);
        let length = captured(facts, n);
        if matrix.kind != ValueKind::Array
            || matrix.dtype != ArrayDtype::RealFloat
            || !matrix.pure
            || (suffix.is_empty() && matrix.ndim != Some(2))
            || !sliceable(facts, idx)
            || length.kind != ValueKind::Scalar
            || length.dtype != ArrayDtype::Int
            || !length.pure
        {
            return;
        }
        let mut diagnostic = checker.diagnostic(
            &RULE,
            call.range(),
            "Gather the indexed entries and sum them in NumPy instead of iterating in Python.",
        );
        diagnostic.evidence.extend([
            numpy_evidence(mat, "Real floating-point NumPy array"),
            numpy_evidence(idx, "Sliceable sequence or array"),
            numpy_evidence(n, "Integer range bound"),
        ]);
        if !has_comment(checker, call)
            && !crate::edits::in_f_string(checker)
            && let Some((arange, import)) = resolve_import(
                checker,
                ImportTarget::ModuleMember {
                    module: "numpy",
                    alias: "np",
                    member: "arange",
                },
                call.start(),
            )
        {
            let matrix = grouped_operand(checker, mat, mat.range());
            let indices = grouped_operand(checker, idx, idx.range());
            let bound = checker.slice(n);
            let text = format!("{matrix}[{arange}({bound}), {indices}[:{bound}]].sum(){suffix}");
            diagnostic.fix = Some(
                Fix::unsafe_edits(expression_edit(checker, call.range(), text), import.edit)
                    .isolate(import.isolation),
            );
        }
        checker.emit(diagnostic);
    }

    // The generator has its own scope. Only follow a single, fully resolved
    // capture to a same-file assignment. Reading a name doesn't rerun its RHS.
    fn captured<'a>(facts: &FileFacts<'_, '_, 'a>, expr: &'a Expr) -> ArrayFacts {
        if let Expr::Name(name) = expr
            && let Some((defs, true, false)) = facts.provider().raw_reaching_definitions(name)
            && let [def] = defs.as_slice()
            && let Some(value) = facts.definition_value(*def)
        {
            let mut array = array_facts(facts, value);
            array.pure = true;
            return array;
        }
        array_facts(facts, expr)
    }

    fn sliceable<'a>(facts: &FileFacts<'_, '_, 'a>, expr: &'a Expr) -> bool {
        let indices = captured(facts, expr);
        indices.pure
            && (matches!(indices.kind, ValueKind::Sequence | ValueKind::Array)
                || ["list", "tuple", "range"]
                    .iter()
                    .any(|name| facts.nominal_instance(expr, "builtins", name)))
    }
}
