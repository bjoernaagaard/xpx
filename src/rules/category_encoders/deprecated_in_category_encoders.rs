use super::{category_member, function_name};
use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_python_semantic::{BindingKind, Imported};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "category_encoders/deprecated-in-category-encoders",
    name: "deprecated-in-category-encoders",
    pack: Pack::CategoryEncoders,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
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
        checker.report_with_fix(&RULE,call.range(),
            "get_feature_names() is deprecated. Use get_feature_names_out() on category_encoders 2.6 or later.",
            Fix::unsafe_edit(Edit::range_replacement("get_feature_names_out".into(),attr.attr.range())));
    } else if let Some(kw) = call.arguments.find_keyword("max_sample")
        && !call.arguments.keywords.iter().any(|kw| kw.arg.is_none())
        && category_member(checker, &call.func) == Some("HashingEncoder")
    {
        let is_pure = matches!(
            kw.value,
            Expr::NumberLiteral(_)
                | Expr::StringLiteral(_)
                | Expr::BooleanLiteral(_)
                | Expr::NoneLiteral(_)
                | Expr::Name(_)
        );
        let fix = remove_keyword_argument(&call.arguments, kw, checker.tokens(), checker.source())
            .map(|edit| {
                if is_pure {
                    Fix::safe_edit(edit)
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
