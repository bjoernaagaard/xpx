use ruff_diagnostics::{Edit, Fix, IsolationLevel};
use ruff_python_ast::traversal::suite;
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, Stmt};
use ruff_source_file::LineRanges;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::{append_keyword, own_line_indentation};
use crate::rules::linearmodels::{first_keyword, has_unpacking, is_model};
use crate::rules::pandas::has_comment;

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
        let fix = is_binding_needless(checker, stmt, bound_name)
            .then(|| {
                let promotable = is_strictly_unused_unexported(checker, stmt, bound_name);
                delete_ordering_import(checker, stmt, promotable)
            })
            .flatten();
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
    // Adding `method="lsmr"` changes solver selection compared to `method="auto"` (which can choose
    // HDFE) and also changes behavior when `lsmr_options=None`, so keep this combined edit unsafe.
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

/// Returns `true` if deleting `stmt`'s binding of `name` cannot break any reference in the scope.
fn is_binding_needless(checker: &Checker<'_>, stmt: &Stmt, name: &str) -> bool {
    let semantic = checker.semantic();
    let scope = semantic.current_scope();
    let Some(this_binding) = scope
        .get_all(name)
        .map(|id| semantic.binding(id))
        .find(|binding| stmt.range().contains_range(binding.range()))
    else {
        return false;
    };
    if this_binding.is_unused() {
        return true;
    }
    // Only `import linearmodels.__future__.ordering` (binding `"linearmodels"`) can be dominated
    // by an earlier unconditional sibling `import linearmodels[...]` in the exact same statement
    // suite with no intervening rebinding or deletion of `linearmodels`.
    if name != "linearmodels" {
        return false;
    }
    let enclosing = semantic
        .current_statement_parent()
        .map(|parent| suite(stmt, parent));
    let block: &[Stmt] = match &enclosing {
        Some(Some(block)) => block,
        Some(None) => return false,
        None => checker.module_body(),
    };
    let Some(prior_import) = block
        .iter()
        .rev()
        .find(|s| s.start() < stmt.start() && is_unconditional_linearmodels_import(s))
    else {
        return false;
    };
    let has_conflicting_intervening_binding =
        scope.get_all(name).map(|id| semantic.binding(id)).any(|b| {
            b.start() > prior_import.start()
                && b.start() < stmt.start()
                && !b
                    .statement(semantic)
                    .is_some_and(is_any_linearmodels_import)
        });
    !has_conflicting_intervening_binding
        && this_binding
            .references()
            .all(|ref_id| semantic.reference(ref_id).start() > prior_import.start())
}

fn is_any_linearmodels_import(stmt: &Stmt) -> bool {
    matches!(
        stmt,
        Stmt::Import(import)
            if import.names.iter().any(|alias| {
                alias.asname.is_none()
                    && (alias.name.as_str() == "linearmodels"
                        || alias.name.as_str().starts_with("linearmodels."))
            })
    )
}

fn is_unconditional_linearmodels_import(stmt: &Stmt) -> bool {
    ordering_import(stmt).is_none() && is_any_linearmodels_import(stmt)
}

/// Returns `true` only when `stmt`'s binding of `name` has zero resolved references in scope AND
/// `name` is not exported via `__all__` (so deleting the import cannot drop a submodule attribute
/// read like `linearmodels.__future__.ordering` or break `from mod import *` / `__all__`).
fn is_strictly_unused_unexported(checker: &Checker<'_>, stmt: &Stmt, name: &str) -> bool {
    let semantic = checker.semantic();
    let scope = semantic.current_scope();
    let Some(this_binding) = scope
        .get_all(name)
        .map(|id| semantic.binding(id))
        .find(|binding| stmt.range().contains_range(binding.range()))
    else {
        return false;
    };
    this_binding.is_unused() && !is_exported_in_dunder_all(checker, name)
}

fn is_exported_in_dunder_all(checker: &Checker<'_>, name: &str) -> bool {
    for stmt in checker.module_body() {
        let value = match stmt {
            Stmt::Assign(assign)
                if assign
                    .targets
                    .iter()
                    .any(|t| matches!(t, Expr::Name(n) if n.id.as_str() == "__all__")) =>
            {
                Some(assign.value.as_ref())
            }
            Stmt::AnnAssign(assign) if matches!(assign.target.as_ref(), Expr::Name(n) if n.id.as_str() == "__all__") => {
                assign.value.as_deref()
            }
            Stmt::AugAssign(assign) if matches!(assign.target.as_ref(), Expr::Name(n) if n.id.as_str() == "__all__") =>
            {
                return true;
            }
            _ => None,
        };
        let Some(expr) = value else {
            continue;
        };
        let elts = match expr {
            Expr::List(list) => Some(list.elts.as_slice()),
            Expr::Tuple(tuple) => Some(tuple.elts.as_slice()),
            _ => None,
        };
        let Some(elts) = elts else {
            return true;
        };
        for elt in elts {
            match elt {
                Expr::StringLiteral(s) if s.value.to_str() == name => return true,
                Expr::StringLiteral(_) => {}
                _ => return true,
            }
        }
    }
    false
}

fn delete_ordering_import<'a>(
    checker: &Checker<'a>,
    stmt: &'a Stmt,
    promotable: bool,
) -> Option<Fix> {
    if has_comment(checker, stmt.range()) {
        return None;
    }
    let parent = checker.semantic().current_statement_parent();
    // One pass can delete every such import, and a block needs a statement.
    let empties_block = parent.is_some_and(|parent| {
        suite(stmt, parent)
            .is_none_or(|block| block.iter().all(|stmt| ordering_import(stmt).is_some()))
    });
    let (edit, is_deletion) = if empties_block
        || own_line_indentation(checker, stmt).is_none()
        || checker
            .indexer()
            .in_multi_statement_line(stmt, checker.source())
    {
        (
            Edit::range_replacement("pass".to_string(), stmt.range()),
            false,
        )
    } else {
        let line = checker.source().full_lines_range(stmt.range());
        if has_comment(checker, line) {
            return None;
        }
        (Edit::range_deletion(line), true)
    };
    let fix = if promotable {
        checker.version_gated_edit("linearmodels", &[5, 0], edit)
    } else {
        Fix::unsafe_edit(edit)
    };
    Some(match (is_deletion, parent) {
        (true, Some(parent)) => fix.isolate(IsolationLevel::Group(u32::from(parent.start()))),
        _ => fix,
    })
}
