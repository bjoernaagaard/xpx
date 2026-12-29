use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-lazy-schema-property",
    name: "polars-lazy-schema-property",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Safe,
    summary: "Resolve LazyFrame schema properties explicitly with collect_schema().",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::super::frames::frame_evidence;
    use super::RULE;
    use crate::checker::Checker;
    use crate::diagnostic::Fact;
    use crate::edits::{expression_edit, in_debug_field};
    use crate::types::ProbeId;
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{ExprAttribute, Stmt};
    use ruff_text_size::{Ranged, TextRange};

    pub fn check(checker: &mut Checker<'_>, attr: &ExprAttribute) {
        let Some(proof) = frame_evidence(checker, &attr.value, ProbeId::PolarsLazyFrame) else {
            return;
        };
        let debug = in_debug_field(checker, attr.range());
        let property = if debug && attr.attr.as_str() != "width" {
            "schema, columns or dtypes"
        } else {
            attr.attr.as_str()
        };
        let message = format!(
            "Polars 2.1.0 emits PerformanceWarning when code reads LazyFrame.{property}. Use collect_schema to make schema resolution explicit."
        );
        let mut diagnostic = checker.diagnostic(&RULE, attr.range(), message);
        // A subclass can override a property independently of collect_schema().
        if !debug
            && let Fact::Type(evidence) = &proof.fact
            && let [class] = evidence.matched_fqns.as_slice()
            && class.matches("polars.lazyframe.frame", "LazyFrame")
        {
            diagnostic.fix = schema_edit(checker, attr).map(Fix::safe_edit);
        }
        diagnostic.evidence.push(proof);
        checker.emit(diagnostic);
    }

    fn schema_edit(checker: &Checker<'_>, attr: &ExprAttribute) -> Option<Edit> {
        let semantic = checker.semantic();
        if semantic.in_annotation()
            || semantic.in_type_alias_value()
            || semantic.in_deferred_type_alias_value()
            || matches!(semantic.current_statement(), Stmt::Match(m) if m.cases.iter().any(|case| case.pattern.range().contains_range(attr.range())))
        {
            return None;
        }
        // Preserve all original tokens (including quotes in pre-3.12 f-strings)
        // and only change the property. Width needs a new, unshadowed builtin.
        let replacement = match attr.attr.as_str() {
            "schema" => "collect_schema()",
            "columns" => "collect_schema().names()",
            "dtypes" => "collect_schema().dtypes()",
            "width"
                if semantic.has_builtin_binding("len")
                    && !checker.is_shadowed_by_active_type_param("len", None)
                    && !semantic
                        .current_scope_ids()
                        .any(|id| checker.externally_rebound(id, "len"))
                    && !semantic.current_scopes().any(|scope| {
                        scope.uses_star_imports()
                            || scope
                                .get_all("len")
                                .any(|id| !semantic.binding(id).kind.is_builtin())
                    }) =>
            {
                let prefix = checker.slice(TextRange::new(attr.start(), attr.attr.start()));
                return Some(expression_edit(
                    checker,
                    attr.range(),
                    format!("len({prefix}collect_schema())"),
                ));
            }
            _ => return None,
        };
        Some(Edit::range_replacement(
            replacement.into(),
            attr.attr.range(),
        ))
    }
}
