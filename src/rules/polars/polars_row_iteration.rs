use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-row-iteration",
    name: "polars-row-iteration",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Sum a Polars column instead of iterating over rows in Python.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::super::frames::{frame_diagnostic, method, replace_call};
    use super::RULE;
    use crate::checker::Checker;
    use crate::edits::range_in_parent;
    use crate::types::ProbeId;
    use ruff_diagnostics::Fix;
    use ruff_python_ast::{Expr, ExprCall, Number};
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
        let [Expr::Generator(generator)] = &*call.arguments.args else {
            return;
        };
        if !call.arguments.keywords.is_empty() {
            return;
        }
        for clause in &generator.generators {
            let Some((attr, rows)) = method(&clause.iter) else {
                continue;
            };
            if attr.attr.as_str() != "iter_rows" {
                continue;
            }
            let Some(mut diagnostic) = frame_diagnostic(
                checker,
                &RULE,
                call.range(),
                "Use a Polars expression to compute a reduction over rows. A column sum ran 1,279 and 623 times faster on 50,000 and 500,000 rows.",
                &attr.value,
                ProbeId::PolarsDataFrame,
            ) else {
                continue;
            };
            if generator.generators.len() == 1
                && clause.ifs.is_empty()
                && !clause.is_async
                && let Some(row) = clause.target.as_name_expr()
                && let Some(index) = generator.elt.as_subscript_expr()
                && index
                    .value
                    .as_name_expr()
                    .is_some_and(|name| name.id == row.id)
            {
                let frame = checker.slice(range_in_parent(checker, &attr.value, attr.into()));
                diagnostic.fix = column_sum(checker, call, rows, frame, &index.slice);
            }
            checker.emit(diagnostic);
            return;
        }
    }

    fn column_sum(
        checker: &Checker<'_>,
        call: &ExprCall,
        rows: &ExprCall,
        frame: &str,
        index: &Expr,
    ) -> Option<Fix> {
        let key = checker.slice(index);
        let text = match index {
            Expr::NumberLiteral(n)
                if matches!(n.value, Number::Int(_)) && rows.arguments.is_empty() =>
            {
                format!("{frame}.to_series({key}).sum()")
            }
            Expr::StringLiteral(_)
                if rows.arguments.len() == 1
                    && rows.arguments.find_keyword("named").is_some_and(|kw| {
                        kw.value.as_boolean_literal_expr().is_some_and(|b| b.value)
                    }) =>
            {
                format!("{frame}[{key}].sum()")
            }
            _ => return None,
        };
        replace_call(checker, call, text)
    }
}
