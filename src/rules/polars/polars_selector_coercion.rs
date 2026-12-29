use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-selector-coercion",
    name: "polars-selector-coercion",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use selectors.by_name when combining column selections.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::rules::polars::{
        is_polars,
        typed::{instances, targets_since},
    };
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{Expr, ExprBinOp, ExprCall};
    use ruff_source_file::LineRanges;
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, bin: &ExprBinOp) {
        if !targets_since(checker, &[2, 0]) {
            return;
        }
        let (Expr::Call(left), Expr::Call(right)) = (&*bin.left, &*bin.right) else {
            return;
        };
        let (col, selector, call) = if is_polars(checker, &left.func, "col") {
            (&*bin.left, &*bin.right, right)
        } else if is_polars(checker, &right.func, "col") {
            (&*bin.right, &*bin.left, left)
        } else {
            return;
        };
        let Expr::Attribute(attr) = &*call.func else {
            return;
        };
        if !matches!(
            attr.attr.as_str(),
            "all"
                | "numeric"
                | "integer"
                | "float"
                | "string"
                | "by_name"
                | "by_dtype"
                | "starts_with"
                | "ends_with"
                | "matches"
        ) || !checker
            .semantic()
            .matches_qualified_name(&attr.value, &["polars", "selectors"])
            || !checker.resolves_unambiguously_to_module(&attr.value, "polars")
        {
            return;
        }
        let Some(mut evidence) = instances(checker, col, &["Expr"]) else {
            return;
        };
        let Some(other) = instances(checker, selector, &["Selector"]) else {
            return;
        };
        evidence.extend(other);
        let mut diagnostic = checker.diagnostic(
            &RULE,
            col.range(),
            "Combining a selector with col produces a value expression. Use selectors.by_name to combine column selections.",
        );
        diagnostic.evidence = evidence;
        if let Expr::Call(ExprCall {
            func, arguments, ..
        }) = col
            && arguments.keywords.is_empty()
            && arguments.args.iter().any(Expr::is_string_literal_expr)
            && !checker.source().contains_line_break(attr.value.range())
            && !checker.indexer().comment_ranges().intersects(bin.range())
        {
            diagnostic.fix = Some(Fix::unsafe_edit(Edit::range_replacement(
                format!("{}.by_name", checker.slice(&*attr.value)),
                func.range(),
            )));
        }
        checker.emit_variant(diagnostic, RULE.since("2.0"));
    }
}
