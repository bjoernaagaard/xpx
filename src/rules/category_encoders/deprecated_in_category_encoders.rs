use super::{category_member, function_name};
use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, UnaryOp};
use ruff_python_semantic::{BindingKind, Imported};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "category_encoders/deprecated-in-category-encoders",
    name: "deprecated-in-category-encoders",
    pack: Pack::CategoryEncoders,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace deprecated feature names access and remove max_sample.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if function_name(&call.func) == Some("get_feature_names") && call.arguments.is_empty() {
        let Expr::Attribute(attr) = &*call.func else {
            return;
        };
        if !is_encoder(checker, &attr.value)
            && !checker.all_assignments_match(&attr.value, |expr| is_encoder(checker, expr))
        {
            return;
        }
        // The sklearn pack owns this method in files importing scikit-learn.
        if checker.semantic().bindings.iter().any(|binding| {
            binding.as_any_import().is_some_and(|import| {
                import.qualified_name().segments().first() == Some(&"sklearn")
            }) || (matches!(binding.kind, BindingKind::FunctionDefinition(_))
                && binding.name(checker.source()) == "get_feature_names")
        }) {
            return;
        }
        let strict_encoder = is_strict_encoder(checker, &attr.value)
            || checker.all_assignments_match(&attr.value, |expr| is_strict_encoder(checker, expr));
        let edit = Edit::range_replacement("get_feature_names_out".into(), attr.attr.range());
        let fix = if strict_encoder {
            checker.version_gated_edit("category-encoders", &[2, 6], edit)
        } else {
            Fix::unsafe_edit(edit)
        };
        checker.report_with_fix(
            &RULE,
            call.range(),
            "get_feature_names() is deprecated. Use get_feature_names_out() on category_encoders 2.6 or later.",
            fix,
        );
    } else if let Some(kw) = call.arguments.find_keyword("max_sample")
        && !call.arguments.keywords.iter().any(|kw| kw.arg.is_none())
        && category_member(checker, &call.func) == Some("HashingEncoder")
    {
        // `max_sample=` controlled multiprocessing batch sizes before category_encoders 2.6.4.
        let pure = is_pure_constant_literal(&kw.value);
        let fix = remove_keyword_argument(&call.arguments, kw, checker.tokens(), checker.source())
            .map(|edit| {
                if pure {
                    checker.version_gated_edit("category-encoders", &[2, 6, 4], edit)
                } else {
                    Fix::unsafe_edit(edit)
                }
            });
        checker.report_full(
            &RULE,
            RULE.severity,
            call.range(),
            "HashingEncoder ignores max_sample since category_encoders 2.6.4. Drop this argument.",
            fix,
        );
    }
}

fn is_pure_constant_literal(expr: &Expr) -> bool {
    match expr {
        Expr::NumberLiteral(_)
        | Expr::StringLiteral(_)
        | Expr::BytesLiteral(_)
        | Expr::BooleanLiteral(_)
        | Expr::NoneLiteral(_) => true,
        Expr::UnaryOp(unary) if matches!(unary.op, UnaryOp::UAdd | UnaryOp::USub) => {
            matches!(unary.operand.as_ref(), Expr::NumberLiteral(_))
        }
        _ => false,
    }
}

fn is_strict_encoder<'a>(checker: &Checker<'a>, mut expr: &'a Expr) -> bool {
    while let Expr::Call(call) = expr {
        if let Some(member) = category_member(checker, &call.func) {
            return member.ends_with("Encoder") || member.ends_with("Wrapper");
        }
        let Expr::Attribute(attr) = &*call.func else {
            break;
        };
        if !matches!(attr.attr.as_str(), "fit" | "set_params" | "set_output") {
            return false;
        }
        expr = &attr.value;
    }
    false
}

fn is_encoder<'a>(checker: &Checker<'a>, mut expr: &'a Expr) -> bool {
    while let Expr::Call(call) = expr {
        if let Some(member) = category_member(checker, &call.func) {
            return member.ends_with("Encoder") || member.ends_with("Wrapper");
        }
        let Expr::Attribute(attr) = &*call.func else {
            break;
        };
        expr = &attr.value;
    }
    false
}
