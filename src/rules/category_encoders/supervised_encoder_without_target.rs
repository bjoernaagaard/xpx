use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::{category_member, handles_errors, is_supervised_encoder};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "category_encoders/supervised-encoder-without-target",
    name: "supervised-encoder-without-target",
    pack: Pack::CategoryEncoders,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Pass the target y when fitting a supervised category_encoders encoder.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return;
    };
    let method = attr.attr.as_str();
    if !matches!(method, "fit" | "fit_transform") || handles_errors(checker) {
        return;
    }
    if call.arguments.args.len() != 1
        || !call.arguments.keywords.is_empty()
        || call.arguments.args[0].is_starred_expr()
    {
        return;
    }

    match attr.value.as_ref() {
        Expr::Call(ctor) => {
            let Some(cls) = category_member(checker, &ctor.func) else {
                return;
            };
            if cls == "TargetEncoder" {
                checker.report(
                    &RULE,
                    call.range(),
                    format!(
                        "The category_encoders TargetEncoder learns from the target, and {method} without it raises on 2.11.2, with TypeError from fit_transform and ValueError from fit. Pass the target as the second argument."
                    ),
                );
            } else if is_supervised_encoder(cls) {
                let c = checker.slice(&*ctor.func);
                checker.report(
                    &RULE,
                    call.range(),
                    format!(
                        "{c} learns from the target, and {method} without it raises on category_encoders 2.11.2, with TypeError from fit_transform and ValueError from fit. Pass the target as the second argument."
                    ),
                );
            }
        }
        Expr::Name(enc)
            if checker.all_assignments_match(&attr.value, |rhs| {
                matches!(
                    rhs,
                    Expr::Call(ctor)
                        if category_member(checker, &ctor.func)
                            .is_some_and(|cls| cls == "TargetEncoder" || is_supervised_encoder(cls))
                )
            }) =>
        {
            let e = enc.id.as_str();
            checker.report(
                &RULE,
                call.range(),
                format!(
                    "{e} is a supervised encoder of category_encoders, and {method} without the target raises on 2.11.2, with TypeError from fit_transform and ValueError from fit. Pass the target as the second argument."
                ),
            );
        }
        _ => {}
    }
}
