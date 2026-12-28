use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::traversal::suite;
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, Stmt};
use ruff_source_file::LineRanges;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::{append_keyword, own_line_indentation};
use crate::rules::linearmodels::{first_keyword, has_unpacking, is_model};

pub static RULE: RuleMeta = RuleMeta {
    id: "linearmodels/deprecated-in-linearmodels",
    name: "deprecated-in-linearmodels",
    pack: Pack::Linearmodels,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace forms that linearmodels 8.0 removes.",
};

const ORDERING_MESSAGE: &str = "linearmodels.__future__.ordering has had no effect since linearmodels 5.0, where the order of the formula became the default. 7.1 gives FutureWarning on the import, and 8.0 removes the module. Delete the import.";
const NESTED_ORDERING_MESSAGE: &str = "linearmodels.__future__.ordering has had no effect since linearmodels 5.0, where the order of the formula became the default. 7.1 gives FutureWarning on the import, and 8.0 removes the module. Take the import out.";
const LSMR_OPTIONS_MESSAGE: &str = "lsmr_options of AbsorbingLS.fit is deprecated and linearmodels 8.0 removes it. 7.1 gives FutureWarning. Pass the same dictionary as absorb_options, with method=\"lsmr\".";
const DROP_MISSING_MESSAGE: &str = "linearmodels.DROP_MISSING has no effect, since observations with missing values are always dropped. 7.1 gives FutureWarning when it is read, and 8.0 removes it. Take it out, and set linearmodels.WARN_ON_MISSING = False to turn off the MissingValueWarning.";

/// Check the imports of `ordering` and `DROP_MISSING`.
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if !matches!(stmt, Stmt::Import(_) | Stmt::ImportFrom(_)) || !checker.is_rule_enabled(&RULE) {
        return;
    }
    if let Some(bound_name) = ordering_import(stmt) {
        let message = if checker.semantic().current_statement_parent().is_none() {
            ORDERING_MESSAGE
        } else {
            NESTED_ORDERING_MESSAGE
        };
        let fix = is_binding_needless(checker, bound_name)
            .then(|| Fix::unsafe_edit(delete_ordering_import(checker, stmt)));
        checker.report_full(&RULE, RULE.severity, stmt.range(), message, fix);
    } else if let Stmt::ImportFrom(import) = stmt
        && import.level == 0
        && import.module.as_deref() == Some("linearmodels")
        && import
            .names
            .iter()
            .any(|alias| alias.name.as_str() == "DROP_MISSING")
    {
        checker.report(&RULE, stmt.range(), DROP_MISSING_MESSAGE);
    }
}

/// Check `linearmodels.DROP_MISSING`.
pub fn check_attribute<'a>(checker: &mut Checker<'a>, attribute: &'a ExprAttribute) {
    if attribute.attr.as_str() == "DROP_MISSING"
        && checker.is_rule_enabled(&RULE)
        && checker.resolves_unambiguously_to_module(&attribute.value, "linearmodels")
        && checker
            .semantic()
            .matches_qualified_name(&attribute.value, &["linearmodels"])
    {
        checker.report(&RULE, attribute.range(), DROP_MISSING_MESSAGE);
    }
}

/// Check the `lsmr_options` keyword of `AbsorbingLS.fit`.
pub fn check_fit<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, model: &'a Expr) {
    let Some(name) = call
        .arguments
        .find_keyword("lsmr_options")
        .and_then(|keyword| keyword.arg.as_ref())
    else {
        return;
    };
    if !checker.is_rule_enabled(&RULE) || !is_model(checker, model, &["AbsorbingLS"]) {
        return;
    }
    let has_new_form = first_keyword(call, &["method", "absorb_options"]).is_some();
    let fix = if has_new_form || has_unpacking(&call.arguments) {
        None
    } else {
        append_keyword(checker, &call.arguments, "method=\"lsmr\"").map(|method| {
            let rename = Edit::range_replacement("absorb_options".to_string(), name.range());
            Fix::unsafe_edits(rename, [method])
        })
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        LSMR_OPTIONS_MESSAGE,
        fix,
    );
}

/// The name that an import of nothing but `linearmodels.__future__.ordering` binds.
fn ordering_import(stmt: &Stmt) -> Option<&'static str> {
    let (names, expected, bound_name) = match stmt {
        Stmt::Import(import) => (
            &import.names,
            "linearmodels.__future__.ordering",
            "linearmodels",
        ),
        Stmt::ImportFrom(import)
            if import.level == 0 && import.module.as_deref() == Some("linearmodels.__future__") =>
        {
            (&import.names, "ordering", "ordering")
        }
        _ => return None,
    };
    matches!(names.as_slice(), [alias] if alias.name.as_str() == expected && alias.asname.is_none())
        .then_some(bound_name)
}

/// Returns `true` if the scope still binds every name it reads without the import of `name`.
fn is_binding_needless(checker: &Checker<'_>, name: &str) -> bool {
    let semantic = checker.semantic();
    let mut bindings = semantic.current_scope().get_all(name);
    match (bindings.next(), bindings.next()) {
        (Some(only), None) => semantic.binding(only).is_unused(),
        _ => true,
    }
}

fn delete_ordering_import<'a>(checker: &Checker<'a>, stmt: &'a Stmt) -> Edit {
    // One pass can delete every such import, and a block needs a statement.
    let empties_block = checker
        .semantic()
        .current_statement_parent()
        .is_some_and(|parent| {
            suite(stmt, parent)
                .is_none_or(|block| block.iter().all(|stmt| ordering_import(stmt).is_some()))
        });
    if empties_block
        || own_line_indentation(checker, stmt).is_none()
        || checker
            .indexer()
            .in_multi_statement_line(stmt, checker.source())
    {
        return Edit::range_replacement("pass".to_string(), stmt.range());
    }
    Edit::range_deletion(checker.source().full_lines_range(stmt.range()))
}
