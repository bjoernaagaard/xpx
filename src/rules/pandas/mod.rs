pub mod aggregate_then_merge_back;
pub mod apply_pd_series;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::{TokenKind, parenthesized_range};
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[&aggregate_then_merge_back::RULE, &apply_pd_series::RULE];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

#[inline]
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return;
    };
    match attr.attr.as_str() {
        "apply" => {
            apply_pd_series::check(checker, call);
        }
        "map" => {
            aggregate_then_merge_back::check(checker, call);
        }
        "merge" => aggregate_then_merge_back::check(checker, call),
        _ => {}
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

/// Returns `true` for a subscript with a text label, such as `df["a"]`.
pub fn is_string_subscript(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Subscript(sub) if matches!(sub.slice.as_ref(), Expr::StringLiteral(_))
    )
}

/// Returns `true` if evaluating `expr` twice is free of call/mutation side effects (e.g.
/// `df["pair"]`, `self.df["pair"]`, not `next(frames)["pair"]`).
pub fn is_repeatable_receiver(expr: &Expr) -> bool {
    match expr {
        Expr::Name(_)
        | Expr::StringLiteral(_)
        | Expr::NumberLiteral(_)
        | Expr::BooleanLiteral(_)
        | Expr::NoneLiteral(_) => true,
        Expr::Attribute(attr) => is_repeatable_receiver(&attr.value),
        Expr::Subscript(sub) => {
            is_repeatable_receiver(&sub.value) && is_repeatable_receiver(&sub.slice)
        }
        Expr::Tuple(tuple) => tuple.elts.iter().all(is_repeatable_receiver),
        _ => false,
    }
}

/// Source of `call`'s receiver, including its parentheses.
pub fn receiver_source<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> &'a str {
    checker.slice(receiver_range(checker, call))
}

fn receiver_range(checker: &Checker<'_>, call: &ExprCall) -> TextRange {
    match call.func.as_ref() {
        Expr::Attribute(attr) => {
            parenthesized_range(attr.value.as_ref().into(), attr.into(), checker.tokens())
                .unwrap_or_else(|| attr.value.range())
        }
        func => func.range(),
    }
}

/// Report `call` with an unsafe fix that replaces it.
///
/// `edits` holds the text for the whole call and an optional import. The fix is withheld when it
/// would drop a comment that sits outside the receiver.
pub fn report_rewrite(
    checker: &mut Checker<'_>,
    rule: &'static RuleMeta,
    call: &ExprCall,
    message: String,
    rewrite: Option<Rewrite>,
) {
    let replaced = TextRange::new(receiver_range(checker, call).end(), call.end());
    let drops_comment = checker
        .tokens()
        .in_range(replaced)
        .iter()
        .any(|token| token.kind() == TokenKind::Comment);
    let fix = rewrite.filter(|_| !drops_comment).map(|rewrite| {
        Fix::unsafe_edits(
            Edit::range_replacement(rewrite.text, call.range()),
            rewrite.import,
        )
    });
    checker.report_full(rule, rule.severity, call.range(), message, fix);
}

/// The text that replaces a call, and the import it needs.
pub struct Rewrite {
    pub text: String,
    pub import: Option<Edit>,
}

impl From<String> for Rewrite {
    fn from(text: String) -> Self {
        Self { text, import: None }
    }
}
