use std::cell::Cell;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Expr, ExprCall};
use ruff_python_semantic::ScopeId;
use ruff_text_size::Ranged;

use super::{
    argument_text, fit_receiver, import_edit_fits, imported_name, is_pipeline, model_name,
    needs_import_in_scope,
};
use crate::checker::Checker;
use crate::edits::insert_import_statement;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::lists_every_argument;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/selector-without-feature-names",
    name: "selector-without-feature-names",
    pack: Pack::Sklego,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Scikit-lego selectors lack set_output and get_feature_names_out.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &ExprCall, receiver: &'a Expr) {
    let found = Cell::new(None);
    let checker_ref: &Checker<'a> = checker;
    let inspect = |scope_id: ScopeId| {
        let found = &found;
        move |expr: &Expr| {
            let Some((name, fix)) = selector(checker_ref, expr, scope_id) else {
                return false;
            };
            // An edit to one of several possible assignments would leave the others broken.
            let multiple = found.take().is_some();
            found.set(Some((name, if multiple { None } else { fix })));
            true
        }
    };
    let binding_scope = |expr: &Expr| {
        expr.as_name_expr()
            .and_then(|name| checker_ref.semantic().resolve_name(name))
            .map_or(checker_ref.semantic().scope_id, |id| {
                checker_ref.semantic().binding(id).scope
            })
    };
    let current_scope = checker_ref.semantic().scope_id;
    let matches = if let Some(pipeline) = fit_receiver(receiver) {
        checker_ref.all_assignments_match(pipeline, inspect(binding_scope(pipeline)))
    } else {
        inspect(current_scope)(receiver)
            || checker_ref.all_assignments_match(receiver, inspect(binding_scope(receiver)))
    };
    if matches && let Some((name, fix)) = found.into_inner() {
        let message = format!(
            "{name} has no set_output and no get_feature_names_out, so this call on a pipeline that holds it raises ValueError or AttributeError. Select the columns with a ColumnTransformer and \"passthrough\", which has both."
        );
        checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
    }
}

fn selector(
    checker: &Checker<'_>,
    expr: &Expr,
    scope_id: ScopeId,
) -> Option<(&'static str, Option<Fix>)> {
    let pipeline = expr.as_call_expr()?;
    if !is_pipeline(model_name(checker, pipeline)?) {
        return None;
    }
    let mut found = None;
    any_over_expr(expr, |step| {
        let Expr::Call(step) = step else { return false };
        let name = match imported_name(checker, &step.func, "sklego") {
            Some("ColumnSelector") => "ColumnSelector",
            Some("ColumnDropper") => "ColumnDropper",
            Some("TypeSelector") => "TypeSelector",
            Some("PandasTypeSelector") => "PandasTypeSelector",
            _ => return false,
        };
        found = Some((name, replace(checker, step, name, scope_id)));
        true
    });
    found
}

fn replace(checker: &Checker<'_>, step: &ExprCall, name: &str, scope_id: ScopeId) -> Option<Fix> {
    let args = &step.arguments;
    if checker.indexer().comment_ranges().intersects(step.range()) || !lists_every_argument(args) {
        return None;
    }
    let mut imports = Vec::new();
    if needs_import_in_scope(
        checker,
        scope_id,
        step.start(),
        "sklearn.compose",
        "ColumnTransformer",
    )? {
        imports.push("ColumnTransformer");
    }
    let replacement = match name {
        "ColumnSelector" | "ColumnDropper" if args.len() == 1 => {
            let columns = args.find_argument_value("columns", 0)?;
            let columns = argument_text(checker, columns);
            if name == "ColumnSelector" {
                format!(r#"ColumnTransformer([("keep", "passthrough", {columns})])"#)
            } else {
                format!(
                    r#"ColumnTransformer([("drop", "drop", {columns})], remainder="passthrough")"#
                )
            }
        }
        "TypeSelector" | "PandasTypeSelector" => {
            if needs_import_in_scope(
                checker,
                scope_id,
                step.start(),
                "sklearn.compose",
                "make_column_selector",
            )? {
                imports.push("make_column_selector");
            }
            let mut options = Vec::new();
            for (position, key) in ["include", "exclude"].into_iter().enumerate() {
                if let Some(value) = args.find_argument_value(key, position) {
                    options.push(format!("dtype_{key}={}", argument_text(checker, value)));
                }
            }
            if options.len() != args.len() {
                return None;
            }
            format!(
                r#"ColumnTransformer([("keep", "passthrough", make_column_selector({}))])"#,
                options.join(", ")
            )
        }
        _ => return None,
    };
    let import = (!imports.is_empty()).then(|| {
        insert_import_statement(
            checker,
            &format!("from sklearn.compose import {}", imports.join(", ")),
        )
    });
    if let Some(ref edit) = import
        && !import_edit_fits(checker, scope_id, step.start(), edit)
    {
        return None;
    }
    Some(Fix::unsafe_edits(
        Edit::range_replacement(replacement, step.range()),
        import,
    ))
}
