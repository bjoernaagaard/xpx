use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, Number, UnaryOp};
use ruff_python_semantic::{BindingKind, Imported};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::interpret::interpret_member;

pub static RULE: RuleMeta = RuleMeta {
    id: "interpret/ebm-invalid-monotonize-args",
    name: "ebm-invalid-monotonize-args",
    pack: Pack::Interpret,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Reject invalid `increasing=` or out-of-range `passthrough=` arguments in EBM `monotonize()`.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, attr: &'a ExprAttribute) {
    if !checker.is_rule_enabled(&RULE) || is_obviously_non_ebm_receiver(checker, &attr.value) {
        return;
    }

    if let Some(inc_kw) = call.arguments.find_keyword("increasing")
        && is_invalid_increasing(&inc_kw.value)
    {
        let val_text = checker.slice(&inc_kw.value);
        let fix = Fix::unsafe_edit(Edit::range_replacement(
            "\"auto\"".to_string(),
            inc_kw.value.range(),
        ));
        checker.report_with_fix(
            &RULE,
            call.range(),
            format!(
                "Invalid EBM monotonize() increasing={val_text} raises ValueError. Pass increasing=\"auto\", True, False, or None."
            ),
            fix,
        );
    }

    if let Some(pt_kw) = call.arguments.find_keyword("passthrough")
        && is_invalid_passthrough(&pt_kw.value)
    {
        let val_text = checker.slice(&pt_kw.value);
        let fix = Fix::unsafe_edit(Edit::range_replacement(
            "0.0".to_string(),
            pt_kw.value.range(),
        ));
        checker.report_with_fix(
            &RULE,
            call.range(),
            format!(
                "EBM monotonize() passthrough={val_text} is outside [0.0, 1.0] and raises ValueError. Pass a float between 0.0 and 1.0 inclusive."
            ),
            fix,
        );
    }
}

fn is_invalid_increasing(expr: &Expr) -> bool {
    match expr {
        Expr::StringLiteral(lit) => lit.value.to_str() != "auto",
        Expr::UnaryOp(unary) => matches!(unary.op, UnaryOp::UAdd | UnaryOp::USub | UnaryOp::Invert),
        Expr::NumberLiteral(num) => {
            matches!(&num.value, Number::Int(int) if !matches!(int.as_u64(), Some(0 | 1)))
        }
        _ => false,
    }
}

fn is_invalid_passthrough(expr: &Expr) -> bool {
    match expr {
        Expr::UnaryOp(unary) => unary.op == UnaryOp::USub,
        Expr::NumberLiteral(num) => match &num.value {
            Number::Int(int) => int.as_u64().is_none_or(|v| v >= 2),
            Number::Float(val) => *val > 1.0,
            Number::Complex { .. } => false,
        },
        _ => false,
    }
}

fn is_obviously_non_ebm_receiver<'a>(checker: &Checker<'a>, receiver: &'a Expr) -> bool {
    if is_non_ebm_expr(checker, receiver) {
        return true;
    }
    if let Expr::Name(name) = receiver {
        if let Some(bid) = checker.semantic().resolve_name(name) {
            let binding = checker.semantic().binding(bid);
            if binding
                .as_any_import()
                .is_some_and(|imp| imp.qualified_name().segments().first() != Some(&"interpret"))
            {
                return true;
            }
            if matches!(
                binding.kind,
                BindingKind::ClassDefinition(_) | BindingKind::FunctionDefinition(_)
            ) {
                return true;
            }
        }
        if checker.all_assignments_match(receiver, |rhs| is_non_ebm_expr(checker, rhs)) {
            return true;
        }
    }
    false
}

fn is_non_ebm_expr<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    match expr {
        Expr::NumberLiteral(_)
        | Expr::StringLiteral(_)
        | Expr::BytesLiteral(_)
        | Expr::BooleanLiteral(_)
        | Expr::NoneLiteral(_)
        | Expr::EllipsisLiteral(_)
        | Expr::FString(_)
        | Expr::TString(_)
        | Expr::List(_)
        | Expr::Tuple(_)
        | Expr::Set(_)
        | Expr::Dict(_)
        | Expr::ListComp(_)
        | Expr::SetComp(_)
        | Expr::DictComp(_)
        | Expr::Generator(_)
        | Expr::Lambda(_) => true,
        Expr::Call(call) => {
            if matches!(
                interpret_member(checker, &call.func),
                Some("ExplainableBoostingClassifier" | "ExplainableBoostingRegressor")
            ) {
                return false;
            }
            // Method call (e.g. `ebm.fit(X, y)`) or arbitrary helper may return an EBM unless
            // it's a direct constructor/class call clearly unrelated to EBM.
            match call.func.as_ref() {
                Expr::Name(n) => {
                    n.id.as_str().starts_with(|c: char| c.is_ascii_uppercase())
                        && !matches!(
                            n.id.as_str(),
                            "ExplainableBoostingClassifier" | "ExplainableBoostingRegressor"
                        )
                }
                Expr::Attribute(a) => {
                    a.attr
                        .as_str()
                        .starts_with(|c: char| c.is_ascii_uppercase())
                        && !matches!(
                            a.attr.as_str(),
                            "ExplainableBoostingClassifier" | "ExplainableBoostingRegressor"
                        )
                }
                _ => false,
            }
        }
        _ => false,
    }
}
