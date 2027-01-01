use ruff_python_ast::{Expr, ExprCall, ExprTuple};
use ruff_text_size::Ranged;

use crate::checker::{Checker, expr_head_name};
use crate::edits::has_class_scope_name_collision;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{ambiguous_class_binding, lists_every_argument};

pub static RULE: RuleMeta = RuleMeta {
    id: "pyarrow/parquet-null-comparison-filter",
    name: "parquet-null-comparison-filter",
    pack: Pack::PyArrow,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Comparing a Parquet field to None can drop rows; use is_null() or is_valid() instead.",
};

const EQUAL_MESSAGE: &str = "Comparing a Parquet field to None can drop null rows. Use a field expression with is_null() to test for nulls.";
const NOT_EQUAL_MESSAGE: &str = "Comparing a Parquet field to None can drop valid rows. Use a field expression with is_valid() to test for non-null values.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if call.arguments.is_empty() || !lists_every_argument(&call.arguments) {
        return;
    }
    let Some(filters) = parquet_filters_arg(checker, call) else {
        return;
    };
    let Expr::List(outer) = filters else {
        return;
    };
    if outer.elts.is_empty() {
        return;
    }

    if outer.elts.iter().all(|elt| as_triple(elt).is_some()) {
        report_triples(checker, &outer.elts);
    } else if outer.elts.iter().all(is_conjunction_list) {
        for branch in &outer.elts {
            if let Expr::List(inner) = branch {
                report_triples(checker, &inner.elts);
            }
        }
    }
}

fn parquet_filters_arg<'a>(checker: &Checker<'_>, call: &'a ExprCall) -> Option<&'a Expr> {
    let sem = checker.semantic();
    let qname = sem.resolve_qualified_name(&call.func)?;
    let accepts_positional = match qname.segments() {
        ["pyarrow", "parquet", "read_table" | "ParquetDataset"] => false,
        ["pyarrow", "parquet", "filters_to_expression"] => true,
        _ => return None,
    };
    let (head, scope) =
        expr_head_name(&call.func).zip(checker.eager_head_binding_scope(&call.func))?;
    if has_class_scope_name_collision(sem, &head.id)
        || ambiguous_class_binding(checker, &call.func)
        || checker.is_shadowed_by_active_type_param(&head.id, Some(scope))
        || !checker.resolves_unambiguously_to_module(&call.func, "pyarrow")
    {
        return None;
    }
    if accepts_positional {
        call.arguments.find_argument_value("filters", 0)
    } else {
        call.arguments.find_keyword("filters").map(|kw| &kw.value)
    }
}

fn is_conjunction_list(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::List(list)
            if !list.elts.is_empty() && list.elts.iter().all(|elt| as_triple(elt).is_some())
    )
}

fn as_triple(expr: &Expr) -> Option<&ExprTuple> {
    match expr {
        Expr::Tuple(tuple)
            if tuple.elts.len() == 3 && !tuple.elts.iter().any(Expr::is_starred_expr) =>
        {
            Some(tuple)
        }
        _ => None,
    }
}

fn report_triples(checker: &mut Checker<'_>, elts: &[Expr]) {
    for elt in elts {
        let Some(tuple) = as_triple(elt) else {
            continue;
        };
        let [
            Expr::StringLiteral(_),
            Expr::StringLiteral(op),
            Expr::NoneLiteral(_),
        ] = tuple.elts.as_slice()
        else {
            continue;
        };
        let message = match op.value.to_str() {
            "=" | "==" => EQUAL_MESSAGE,
            "!=" => NOT_EQUAL_MESSAGE,
            _ => continue,
        };
        checker.report(&RULE, tuple.range(), message);
    }
}
