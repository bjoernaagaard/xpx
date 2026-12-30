use std::cell::Cell;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::parenthesized_range;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::{category_member, is_supervised_encoder};
use crate::checker::Checker;
use crate::edits::has_comment_or_continuation;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "category_encoders/transform-with-test-target",
    name: "transform-with-test-target",
    pack: Pack::CategoryEncoders,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Do not pass test labels y to a supervised category_encoders transform call.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return;
    };
    if attr.attr.as_str() != "transform" {
        return;
    }
    let Expr::Name(enc) = attr.value.as_ref() else {
        return;
    };
    let Some((x_expr, y_expr)) = extract_transform_args(call) else {
        return;
    };
    if matches!(y_expr, Expr::BooleanLiteral(_) | Expr::NoneLiteral(_)) {
        return;
    }
    let x_range = parenthesized_range(x_expr.into(), (&call.arguments).into(), checker.tokens())
        .unwrap_or_else(|| x_expr.range());
    let x_text = checker.slice(x_range);
    if !is_test_or_validation_input(x_text) {
        return;
    }

    let saw_loo = Cell::new(false);
    let is_supervised = checker.all_assignments_match(&attr.value, |rhs| {
        let Some(cls) = encoder_ctor_name(checker, rhs) else {
            return false;
        };
        if cls == "LeaveOneOutEncoder" {
            saw_loo.set(true);
            return true;
        }
        cls == "TargetEncoder" || cls == "PolynomialWrapper" || is_supervised_encoder(cls)
    });
    if !is_supervised {
        return;
    }

    let e = enc.id.as_str();
    let y_text = checker.slice(y_expr);
    let fix = (!has_comment_or_continuation(checker, call.arguments.range())).then(|| {
        Fix::unsafe_edit(Edit::range_replacement(
            format!("{e}.transform({x_text})"),
            call.range(),
        ))
    });
    let (severity, message) = if saw_loo.get() {
        (
            Severity::Error,
            format!(
                "transform({x_text}, {y_text}) gives a LeaveOneOutEncoder the test labels, and it takes each row's own label out of its code. It scored 0.691 AUC on data with no signal, against 0.517 without the labels. Call {e}.transform({x_text})."
            ),
        )
    } else {
        (
            Severity::Warning,
            format!(
                "transform({x_text}, {y_text}) passes the test labels to the encoder. The target in transform is for the training rows, where it adds the noise of sigma or randomized=True. Call {e}.transform({x_text})."
            ),
        )
    };
    checker.report_full(&RULE, severity, call.range(), message, fix);
}

fn extract_transform_args(call: &ExprCall) -> Option<(&Expr, &Expr)> {
    let args = &call.arguments;
    if args.len() != 2 {
        return None;
    }
    let x = args.args.first()?;
    if x.is_starred_expr() {
        return None;
    }
    if args.args.len() == 2 && args.keywords.is_empty() {
        let y = &args.args[1];
        if y.is_starred_expr() {
            return None;
        }
        return Some((x, y));
    }
    if args.args.len() == 1
        && let [kw] = args.keywords.as_ref()
        && kw.arg.as_deref() == Some("y")
    {
        return Some((x, &kw.value));
    }
    None
}

fn encoder_ctor_name<'a>(checker: &Checker<'a>, mut expr: &'a Expr) -> Option<&'a str> {
    while let Expr::Call(call) = expr {
        if let Some(cls) = category_member(checker, &call.func) {
            return Some(cls);
        }
        let Expr::Attribute(attr) = call.func.as_ref() else {
            return None;
        };
        expr = &attr.value;
    }
    None
}

fn is_test_or_validation_input(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("train")
        || lower.contains("concat")
        || lower.contains("append")
        || lower.contains("stack")
    {
        return false;
    }
    let bytes = lower.as_bytes();
    if has_alpha_bounded(&lower, bytes, "test") || has_alpha_bounded(&lower, bytes, "holdout") {
        return true;
    }
    for word in ["validation", "valid", "val"] {
        let mut start = 0;
        while let Some(offset) = lower[start..].find(word) {
            let pos = start + offset;
            let end = pos + word.len();
            let after_ok = end == bytes.len() || !bytes[end].is_ascii_alphabetic();
            if after_ok && valid_val_prefix(&lower[..pos]) {
                return true;
            }
            start = pos + 1;
        }
    }
    false
}

fn has_alpha_bounded(haystack: &str, bytes: &[u8], needle: &str) -> bool {
    let mut start = 0;
    while let Some(offset) = haystack[start..].find(needle) {
        let pos = start + offset;
        let end = pos + needle.len();
        let before_ok = pos == 0 || !bytes[pos - 1].is_ascii_alphabetic();
        let after_ok = end == bytes.len() || !bytes[end].is_ascii_alphabetic();
        if before_ok && after_ok {
            return true;
        }
        start = pos + 1;
    }
    false
}

fn valid_val_prefix(prefix: &str) -> bool {
    if prefix.is_empty() {
        return true;
    }
    for tag in ["x_", "df_", "data_"] {
        if let Some(before) = prefix.strip_suffix(tag)
            && before
                .as_bytes()
                .last()
                .is_none_or(|b| !b.is_ascii_alphabetic())
        {
            return true;
        }
    }
    false
}
