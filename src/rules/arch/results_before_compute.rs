use std::cell::Cell;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::any_over_body;
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Expr, ExprAttribute, ExprContext, ExprName};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::own_line_indentation;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::{COMPARISONS, is_instance_of};
use crate::rules::in_raises_context;

pub static RULE: RuleMeta = RuleMeta {
    id: "arch/results-before-compute",
    name: "results-before-compute",
    pack: Pack::Arch,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Call `compute` before reading the results of an `arch` multiple comparison test.",
};

pub fn check<'a>(checker: &mut Checker<'a>, attribute: &'a ExprAttribute) {
    if !attribute.ctx.is_load()
        || !matches!(
            attribute.attr.as_str(),
            "pvalues"
                | "critical_values"
                | "better_models"
                | "superior_models"
                | "included"
                | "excluded"
        )
        || !checker.is_rule_enabled(&RULE)
        || !is_instance_of(checker, &attribute.value, COMPARISONS)
    {
        return;
    }
    let fix = if let Expr::Name(test) = attribute.value.as_ref() {
        if may_reach_compute(checker, test) {
            return;
        }
        compute_fix(checker, test)
    } else {
        None
    };
    if in_raises_context(checker) {
        return;
    }
    let message = format!(
        "{} is read here, and this file never calls compute on the object, so reading it raises RuntimeError. Call compute first, which runs the bootstrap.",
        attribute.attr,
    );
    checker.report_full(&RULE, RULE.severity, attribute.range(), message, fix);
}

/// Returns `true` if the file calls `test.compute`, or reads `test` without a dot after it, so that
/// it can reach `compute` under another name.
fn may_reach_compute(checker: &Checker<'_>, test: &ExprName) -> bool {
    let is_test = |expr: &Expr| matches!(expr, Expr::Name(name) if name.id == test.id);
    let reads = Cell::new(0usize);
    let attribute_reads = Cell::new(0usize);
    let computes = any_over_body(checker.module_body(), |expr| {
        match expr {
            Expr::Name(name) if name.id == test.id && name.ctx != ExprContext::Store => {
                reads.set(reads.get() + 1);
            }
            Expr::Attribute(attr) if is_test(&attr.value) => {
                attribute_reads.set(attribute_reads.get() + 1);
                return attr.attr.as_str() == "compute";
            }
            _ => {}
        }
        false
    });
    computes || reads.get() != attribute_reads.get()
}

/// Insert `test.compute()` on the line after the only assignment of `test`.
fn compute_fix(checker: &Checker<'_>, test: &ExprName) -> Option<Fix> {
    let semantic = checker.semantic();
    let binding = semantic.binding(semantic.only_binding(test)?);
    let assignment = binding.statement(semantic)?;
    let indentation = own_line_indentation(checker, assignment)?;
    // Keep a trailing comment on the line of the assignment.
    let end = match checker.tokens().after(assignment.end()).first() {
        Some(token) if token.kind() == TokenKind::Comment => token.end(),
        _ => assignment.end(),
    };
    let newline = checker.stylist().line_ending().as_str();
    let edit = Edit::insertion(format!("{newline}{indentation}{}.compute()", test.id), end);
    Some(Fix::unsafe_edit(edit))
}
