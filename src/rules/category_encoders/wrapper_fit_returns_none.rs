use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::parenthesized_range;
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_text_size::{Ranged, TextRange};

use super::{category_member, handles_errors};
use crate::checker::Checker;
use crate::edits::has_comment_or_continuation;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "category_encoders/wrapper-fit-returns-none",
    name: "wrapper-fit-returns-none",
    pack: Pack::CategoryEncoders,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Do not chain or assign the result of PolynomialWrapper.fit or NestedCVWrapper.fit.",
};

enum WrapperReceiver<'a> {
    Inline(&'a str),
    Named(&'a str),
}

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Expr::Attribute(fit_attr) = call.func.as_ref() else {
        return;
    };
    if fit_attr.attr.as_str() != "fit" || handles_errors(checker) {
        return;
    }

    let receiver = match fit_attr.value.as_ref() {
        Expr::Call(ctor) if is_wrapper_ctor(checker, ctor) => {
            WrapperReceiver::Inline(checker.slice(&*ctor.func))
        }
        Expr::Name(name)
            if checker.all_assignments_match(
                &fit_attr.value,
                |rhs| matches!(rhs, Expr::Call(ctor) if is_wrapper_ctor(checker, ctor)),
            ) =>
        {
            WrapperReceiver::Named(name.id.as_str())
        }
        _ => return,
    };

    let (parent, grandparent) = {
        let mut ancestors = checker.semantic().current_expressions().skip(1);
        (ancestors.next(), ancestors.next())
    };
    if let Some(parent) = parent {
        let Expr::Attribute(outer_attr) = parent else {
            return;
        };
        if outer_attr.value.range() != call.range() {
            return;
        }
        if let WrapperReceiver::Inline(w) = receiver
            && outer_attr.attr.as_str() == "transform"
            && let Some(Expr::Call(transform_call)) = grandparent
            && transform_call.func.range() == outer_attr.range()
            && let Some((x_name, y_expr)) = matching_fit_transform_args(call, transform_call)
        {
            let has_wrapping_parens =
                parenthesized_range(call.into(), outer_attr.into(), checker.tokens()).is_some()
                    || parenthesized_range(fit_attr.into(), call.into(), checker.tokens())
                        .is_some()
                    || parenthesized_range(
                        outer_attr.into(),
                        transform_call.into(),
                        checker.tokens(),
                    )
                    .is_some();
            let fix = (!has_wrapping_parens
                && !has_comment_or_continuation(checker, call.arguments.range())
                && !has_comment_or_continuation(checker, transform_call.arguments.range())
                && !checker
                    .indexer()
                    .comment_ranges()
                    .intersects(TextRange::new(fit_attr.attr.start(), transform_call.end())))
            .then(|| {
                let y = checker.slice(y_expr);
                Fix::unsafe_edit(Edit::range_replacement(
                    format!("fit_transform({x_name}, {y})"),
                    TextRange::new(fit_attr.attr.start(), transform_call.end()),
                ))
            });
            checker.report_full(
                &RULE,
                RULE.severity,
                transform_call.range(),
                format!(
                    "fit of {w} returns None on category_encoders 2.11.2, so transform on its result raises AttributeError. Use fit_transform for the training data."
                ),
                fix,
            );
            return;
        }
        let m = outer_attr.attr.as_str();
        let message = match receiver {
            WrapperReceiver::Inline(w) => format!(
                "fit of {w} returns None on category_encoders 2.11.2, so .{m} on its result raises AttributeError. Call fit on one line and {m} on the next, or call fit_transform."
            ),
            WrapperReceiver::Named(e) => format!(
                "{e} is a wrapper of category_encoders, and its fit returns None on 2.11.2, so the result of this call is None. Call fit on a line of its own and use {e} afterwards."
            ),
        };
        checker.report(&RULE, outer_attr.range(), message);
        return;
    }

    let stmt = checker.semantic().current_statement();
    let target = match stmt {
        Stmt::Assign(assign)
            if assign.value.range() == call.range() && !assign.targets.is_empty() =>
        {
            checker.slice(&assign.targets[0])
        }
        Stmt::AnnAssign(ann)
            if ann
                .value
                .as_deref()
                .is_some_and(|v| v.range() == call.range()) =>
        {
            checker.slice(&*ann.target)
        }
        _ => return,
    };
    let message = match receiver {
        WrapperReceiver::Inline(w) => format!(
            "fit of {w} returns None on category_encoders 2.11.2, so {target} holds None and not the fitted wrapper. Assign the wrapper first and call fit on the next line."
        ),
        WrapperReceiver::Named(e) => format!(
            "{e} is a wrapper of category_encoders, and its fit returns None on 2.11.2, so the result of this call is None. Call fit on a line of its own and use {e} afterwards."
        ),
    };
    checker.report(&RULE, stmt.range(), message);
}

fn is_wrapper_ctor<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> bool {
    matches!(
        category_member(checker, &call.func),
        Some("PolynomialWrapper" | "NestedCVWrapper")
    )
}

fn matching_fit_transform_args<'a>(
    fit_call: &'a ExprCall,
    transform_call: &'a ExprCall,
) -> Option<(&'a str, &'a Expr)> {
    if fit_call.arguments.args.len() != 2
        || !fit_call.arguments.keywords.is_empty()
        || transform_call.arguments.args.len() != 1
        || !transform_call.arguments.keywords.is_empty()
    {
        return None;
    }
    let Expr::Name(fit_x) = &fit_call.arguments.args[0] else {
        return None;
    };
    let y = &fit_call.arguments.args[1];
    if y.is_starred_expr() {
        return None;
    }
    let Expr::Name(trans_x) = &transform_call.arguments.args[0] else {
        return None;
    };
    (fit_x.id == trans_x.id).then_some((fit_x.id.as_str(), y))
}
