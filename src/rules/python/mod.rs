pub mod citation_outside_references;
pub mod comprehension_among_arguments;
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use ruff_python_semantic::ScopeKind;
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &citation_outside_references::RULE,
    &comprehension_among_arguments::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(checker: &mut Checker<'a>, _module: &'a ModModule) {
    citation_outside_references::check(checker);
}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    match expr {
        Expr::ListComp(_) | Expr::SetComp(_) | Expr::Generator(_) | Expr::DictComp(_) => {
            check_comprehension(checker, expr);
        }
        _ => {}
    }
}

#[inline]
pub fn check_call<'a>(_checker: &mut Checker<'a>, _call: &'a ExprCall) {}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

fn direct_statement<'a>(checker: &Checker<'a>, range: TextRange) -> Option<&'a Stmt> {
    if !matches!(
        checker.semantic().current_scope().kind,
        ScopeKind::Function(_)
    ) {
        return None;
    }
    let stmt = checker.semantic().current_statement();
    let value = match stmt {
        Stmt::Return(r) => r.value.as_deref()?,
        Stmt::Assign(a) => &a.value,
        Stmt::AnnAssign(a) => a.value.as_deref()?,
        Stmt::Expr(e) => &e.value,
        _ => return None,
    };
    (value.range() == range).then_some(stmt)
}

fn free_local(checker: &Checker<'_>, name: &str) -> bool {
    let ScopeKind::Function(func) = checker.semantic().current_scope().kind else {
        return false;
    };
    checker.semantic().is_available(name)
        && !checker.semantic().has_builtin_binding(name)
        && !ruff_python_ast::helpers::any_over_body(
            &func.body,
            |e| matches!(e,Expr::Name(n) if n.id==name),
        )
}

fn plural(item: &Expr) -> Option<String> {
    let word = match item {
        Expr::Name(n) => n.id.as_str(),
        Expr::Attribute(a) => a.attr.as_str(),
        Expr::Subscript(s) => s.slice.as_string_literal_expr()?.value.to_str(),
        Expr::Call(c) => {
            let attr = &c.func.as_attribute_expr()?.attr;
            if attr == "read_parquet" {
                return Some("frames".to_owned());
            }
            return plural(&c.func.as_attribute_expr()?.value);
        }
        _ => return None,
    };
    if !word.starts_with(|c: char| c.is_ascii_alphabetic())
        || !word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return None;
    }
    let name = format!("{word}s");
    (!matches!(name.as_str(), "as" | "is" | "class" | "pass")).then_some(name)
}

fn check_comprehension(checker: &mut Checker<'_>, expr: &Expr) {
    if checker.is_rule_enabled(&comprehension_among_arguments::RULE) {
        comprehension_among_arguments::check(checker, expr);
    }
}
