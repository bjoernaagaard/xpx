use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/float-around-number",
    name: "float-around-number",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid converting a float64 scalar to float unnecessarily.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;

    use crate::registry::FixSafety;
    use crate::rules::python::report_conversion;
    use crate::types::{ValueKind, array_facts};
    use ruff_python_ast::{Expr, ExprCall, helpers::any_over_expr};

    pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, value: &'a Expr) {
        if !matches!(
            value,
            Expr::Name(_)
                | Expr::Attribute(_)
                | Expr::Subscript(_)
                | Expr::BinOp(_)
                | Expr::UnaryOp(_)
        ) || any_over_expr(value, |expr| match expr {
            Expr::Name(n) => text_source(&n.id),
            Expr::Attribute(a) => text_source(&a.attr),
            Expr::StringLiteral(_) | Expr::FString(_) => true,
            _ => false,
        }) {
            return;
        }
        let Some(facts) = checker.facts() else {
            return;
        };
        let array = array_facts(facts, value);
        if array.float64 && array.kind == ValueKind::Scalar {
            report_conversion(
                checker,
                &RULE,
                call,
                value,
                (value, "This scalar already has float64 precision"),
                FixSafety::Unsafe,
            );
        }
    }

    fn text_source(name: &str) -> bool {
        name == "args"
            || [
                "environ", "argv", "getenv", "headers", "match", "group", "split", "strip", "text",
                "line", "token", "field", "raw",
            ]
            .iter()
            .any(|part| name.contains(part))
    }
}
