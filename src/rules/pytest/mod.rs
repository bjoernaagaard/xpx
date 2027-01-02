pub mod test_rerun;
pub mod test_skip;
pub mod test_suppressed_health_check;
pub mod wide_scope_instance_fixture;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Decorator, Expr, ExprAttribute, ExprCall, Stmt};
use ruff_source_file::LineRanges;
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};
use crate::rules::last_identifier;

pub const RULES: &[&RuleMeta] = &[
    &test_rerun::RULE,
    &test_skip::RULE,
    &test_suppressed_health_check::RULE,
    &wide_scope_instance_fixture::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_stmt(checker: &mut Checker<'_>, stmt: &Stmt) {
    match stmt {
        Stmt::FunctionDef(func) => {
            check_decorators(checker, &func.decorator_list);
            if checker.is_rule_enabled(&wide_scope_instance_fixture::RULE) {
                wide_scope_instance_fixture::check(checker, func);
            }
        }
        Stmt::ClassDef(cls) => check_decorators(checker, &cls.decorator_list),
        Stmt::Import(_) | Stmt::ImportFrom(_) if checker.is_rule_enabled(&test_rerun::RULE) => {
            test_rerun::check_import(checker, stmt);
        }
        _ => {}
    }
}

fn check_decorators(checker: &mut Checker<'_>, decorators: &[Decorator]) {
    if decorators.is_empty() {
        return;
    }
    if checker.is_rule_enabled(&test_rerun::RULE) {
        test_rerun::check_decorators(checker, decorators);
    }
    if checker.is_rule_enabled(&test_skip::RULE) {
        test_skip::check_decorators(checker, decorators);
    }
}

#[inline]
pub fn check_call(checker: &mut Checker<'_>, call: &ExprCall) {
    if call.arguments.keywords.is_empty() {
        return;
    }
    if last_identifier(&call.func) == Some("xfail") && checker.is_rule_enabled(&test_skip::RULE) {
        test_skip::check_call(checker, call);
    }
    if checker.is_rule_enabled(&test_suppressed_health_check::RULE) {
        test_suppressed_health_check::check(checker, call);
    }
}

#[inline]
pub fn check_attribute(checker: &mut Checker<'_>, attr: &ExprAttribute) {
    match attr.attr.as_str() {
        "flaky" if checker.is_rule_enabled(&test_rerun::RULE) => {
            test_rerun::check_attribute(checker, attr);
        }
        "skip" if checker.is_rule_enabled(&test_skip::RULE) => {
            test_skip::check_attribute(checker, attr);
        }
        _ => {}
    }
}

fn is_direct_decorator_target(checker: &Checker<'_>, range: TextRange) -> bool {
    let decorators = match checker.semantic().current_statement() {
        Stmt::FunctionDef(func) => func.decorator_list.as_slice(),
        Stmt::ClassDef(cls) => cls.decorator_list.as_slice(),
        _ => return false,
    };
    decorators.iter().any(|dec| {
        dec.expression.range() == range
            || matches!(&dec.expression, Expr::Call(c) if c.func.range() == range)
    })
}

fn delete_decorator(checker: &Checker<'_>, dec: &Decorator) -> Option<Fix> {
    let source = checker.source();
    let line_start = source.line_start(dec.start());
    let line_end = source.line_end(dec.end());
    let full_end = source.full_line_end(dec.end());
    let before = &source[usize::from(line_start)..usize::from(dec.start())];
    let after = &source[usize::from(dec.end())..usize::from(line_end)];
    if !before.bytes().all(|b| matches!(b, b' ' | b'\t')) {
        return None;
    }
    if after.bytes().all(|b| matches!(b, b' ' | b'\t')) {
        Some(Fix::unsafe_edit(Edit::range_deletion(TextRange::new(
            line_start, full_end,
        ))))
    } else if after.trim_start().starts_with('#') {
        Some(Fix::unsafe_edit(Edit::range_deletion(dec.range())))
    } else {
        None
    }
}
