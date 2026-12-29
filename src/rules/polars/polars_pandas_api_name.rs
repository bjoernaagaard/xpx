use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-pandas-api-name",
    name: "polars-pandas-api-name",
    pack: Pack::Polars,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use Polars equivalents of pandas API names.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::super::frames::frame_diagnostic;
    use super::RULE;
    use crate::checker::Checker;
    use crate::types::ProbeId;
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{ExceptHandler, Expr, ExprAttribute, Stmt, helpers::any_over_expr};
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, attr: &ExprAttribute) {
        let name = attr.attr.as_str();
        let rename = match name {
            "groupby" => Some("group_by"),
            "fillna" => Some("fill_null"),
            "dropna" => Some("drop_nulls"),
            "sort_values" => Some("sort"),
            "isna" => Some("is_null"),
            "notna" => Some("is_not_null"),
            "merge" | "apply" | "loc" | "iloc" | "iterrows" | "reset_index" | "set_index" => None,
            _ => return,
        };
        if checker
            .semantic()
            .current_statements()
            .any(compatibility_guard)
        {
            return;
        }
        let message = if let Some(new) = rename {
            format!("Polars 2.1.0 raises AttributeError for {name}. Use {new} instead.")
        } else {
            "Polars 2.1.0 raises AttributeError for this pandas API name. Use Polars equivalents such as group_by, join, fill_null, drop_nulls, sort, is_null, is_not_null, or Polars expressions instead.".to_owned()
        };
        let Some(mut diagnostic) = frame_diagnostic(
            checker,
            &RULE,
            attr.range(),
            message,
            &attr.value,
            ProbeId::PolarsFrameOrSeries,
        ) else {
            return;
        };
        diagnostic.fix = rename
            .map(|new| Fix::unsafe_edit(Edit::range_replacement(new.into(), attr.attr.range())));
        checker.emit(diagnostic);
    }

    fn compatibility_guard(stmt: &Stmt) -> bool {
        match stmt {
            Stmt::If(branch) => any_over_expr(&branch.test, |expr| match expr {
                Expr::Name(name) => matches!(name.id.as_str(), "hasattr" | "__version__"),
                Expr::Attribute(attr) => matches!(attr.attr.as_str(), "hasattr" | "__version__"),
                _ => false,
            }),
            Stmt::Try(block) => block.handlers.iter().any(|handler| {
                let ExceptHandler::ExceptHandler(handler) = handler;
                handler.type_.as_deref().is_some_and(|ty| {
                    any_over_expr(ty, |expr| {
                        let name = match expr {
                            Expr::Name(name) => name.id.as_str(),
                            Expr::Attribute(attr) => attr.attr.as_str(),
                            _ => return false,
                        };
                        matches!(name, "AttributeError" | "TypeError" | "ImportError")
                    })
                })
            }),
            _ => false,
        }
    }
}
