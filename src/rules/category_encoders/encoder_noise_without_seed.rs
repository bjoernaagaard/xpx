use crate::checker::Checker;
use crate::edits::append_non_generator_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::lists_every_argument;
use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall, Number, helpers::any_over_body};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "category_encoders/encoder-noise-without-seed",
    name: "encoder-noise-without-seed",
    pack: Pack::CategoryEncoders,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Set a seed for randomized encoders and shuffled folds.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, name: &str) {
    let args = &call.arguments;
    if args.find_keyword("random_state").is_some()
        || !lists_every_argument(args)
        || args.args.len() >= 7
    {
        return;
    }
    let reason = match name {
        "GLMMEncoder" | "JamesSteinEncoder" | "MEstimateEncoder" | "WOEEncoder"
            if args
                .find_keyword("randomized")
                .is_some_and(|kw| matches!(&kw.value,Expr::BooleanLiteral(b) if b.value)) =>
        {
            "adds random noise"
        }
        "LeaveOneOutEncoder" | "CatBoostEncoder"
            if args
                .find_keyword("sigma")
                .is_some_and(|kw| has_noise(&kw.value)) =>
        {
            "adds random noise"
        }
        "NestedCVWrapper"
            if args.args.len() < 3
                && args
                    .find_keyword("shuffle")
                    .is_none_or(|kw| !matches!(&kw.value,Expr::BooleanLiteral(b) if !b.value))
                && args.find_argument_value("cv", 1).is_none_or(
                    |cv| matches!(cv,Expr::NumberLiteral(n) if matches!(n.value,Number::Int(_))),
                ) =>
        {
            "shuffles its folds"
        }
        _ => return,
    };
    if any_over_body(checker.module_body(), |expr| {
        matches!(expr,Expr::Call(seed) if
        matches!(&*seed.func,Expr::Attribute(attr) if attr.attr.as_str()=="seed" && matches!(&*attr.value,Expr::Attribute(module) if module.attr.as_str()=="random")))
    }) {
        return;
    }
    let fix = append_non_generator_argument(checker, args, "random_state=0").map(Fix::unsafe_edit);
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        format!("{name} {reason} on every run. Pass random_state for reproducible codes."),
        fix,
    );
}

fn has_noise(expr: &Expr) -> bool {
    match expr {
        Expr::NoneLiteral(_) => false,
        Expr::NumberLiteral(n) => {
            !matches!(&n.value, Number::Int(i) if i.as_u64() == Some(0))
                && !matches!(n.value, Number::Float(0.0))
        }
        _ => true,
    }
}
