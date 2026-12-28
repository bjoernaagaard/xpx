use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_text_size::Ranged;

use super::{import_edit_fits, imported_name, needs_import};
use crate::checker::Checker;
use crate::edits::ensure_from_import;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/log-step-extra-bare",
    name: "log-step-extra-bare",
    pack: Pack::Sklego,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "`log_step_extra` needs at least one logging function.",
};

const BARE: &str = "A bare @log_step_extra takes the decorated function as a log function, so calling the function returned another function, not a frame. Pass the log functions, as in @log_step_extra(len).";
const EMPTY: &str = "log_step_extra without a log function raises ValueError \"Supply at least one log_function for log_step_extra\". Pass the log functions, as in @log_step_extra(len), or use @log_step.";

pub fn check(checker: &mut Checker<'_>, expr: &Expr) {
    match expr {
        Expr::Call(call)
            if call.arguments.is_empty()
                && imported_name(checker, &call.func, "sklego") == Some("log_step_extra") =>
        {
            let fix = replace(checker, call);
            checker.report_full(&RULE, RULE.severity, call.range(), EMPTY, fix);
        }
        Expr::Name(_) | Expr::Attribute(_)
            if checker.semantic().current_expression_parent().is_none() =>
        {
            let decorators = match checker.semantic().current_statement() {
                Stmt::FunctionDef(f) => &f.decorator_list,
                Stmt::ClassDef(c) => &c.decorator_list,
                _ => return,
            };
            if let Some(decorator) = decorators
                .iter()
                .find(|d| d.expression.range() == expr.range())
                && imported_name(checker, expr, "sklego") == Some("log_step_extra")
            {
                checker.report(&RULE, decorator.range(), BARE);
            }
        }
        _ => {}
    }
}

fn replace(checker: &Checker<'_>, call: &ExprCall) -> Option<Fix> {
    if checker
        .indexer()
        .comment_ranges()
        .intersects(call.arguments.range())
    {
        return None;
    }
    let mut edits = vec![Edit::range_deletion(call.arguments.range())];
    let range = match call.func.as_ref() {
        Expr::Attribute(a) => a.attr.range(),
        Expr::Name(n) => {
            if needs_import(checker, call.start(), "sklego.pandas_utils", "log_step")? {
                let edit = ensure_from_import(checker, "sklego.pandas_utils", "log_step");
                if let Some(ref e) = edit
                    && !import_edit_fits(checker, checker.semantic().scope_id, call.start(), e)
                {
                    return None;
                }
                edits.extend(edit);
            }
            n.range()
        }
        _ => return None,
    };
    Some(Fix::unsafe_edits(
        Edit::range_replacement("log_step".into(), range),
        edits,
    ))
}
