use ruff_python_ast::{Expr, ExprBinOp, InterpolatedStringElements, Number, UnaryOp};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::{Checker, expr_head_name};
use crate::edits::is_unconditional_in_scope;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/exp-minus-one",
    name: "exp-minus-one",
    pack: Pack::Python,
    severity: Severity::Info,
    fix_safety: FixSafety::None,
    summary: "Use math.expm1(x) for exp(x) - 1 and -math.expm1(x) for 1 - exp(x).",
};

const EXP_MINUS_ONE: &str = "For exponents near zero, `exp(x) - 1` can lose precision. Use `math.expm1(x)` with the same argument if rounding and the sign of zero may change.";
const ONE_MINUS_EXP: &str = "For exponents near zero, `1 - exp(x)` can lose precision. Use `(-math.expm1(x))` with the same argument if rounding and the sign of zero may change.";
const IMPORT_HINT: &str = " Import `expm1` from `math` if needed.";

pub fn check(checker: &mut Checker<'_>, sub: &ExprBinOp) {
    let (call, exp_on_left) = match (sub.left.as_ref(), sub.right.as_ref()) {
        (Expr::Call(call), other) if is_one(other) => (call, true),
        (other, Expr::Call(call)) if is_one(other) => (call, false),
        _ => return,
    };
    let ([arg], []) = (&*call.arguments.args, &*call.arguments.keywords) else {
        return;
    };
    let constant = match arg {
        Expr::UnaryOp(u) if matches!(u.op, UnaryOp::UAdd | UnaryOp::USub) => &u.operand,
        other => other,
    };
    let (range, sem) = (sub.range(), checker.semantic());
    let skipped = sem.in_annotation()
        || sem.in_type_alias_value()
        || sem.current_expressions().skip(1).any(|expr| match expr {
            Expr::TString(_) => true,
            Expr::FString(f) => f.value.f_strings().any(|p| in_debug(&p.elements, range)),
            _ => false,
        });
    if arg.is_starred_expr()
        || constant.is_number_literal_expr()
        || skipped
        || !is_math_exp(checker, &call.func)
    {
        return;
    }
    let base = [ONE_MINUS_EXP, EXP_MINUS_ONE][usize::from(exp_on_left)];
    let hint = ["", IMPORT_HINT][usize::from(call.func.is_name_expr())];
    checker.report(&RULE, range, format!("{base}{hint}"));
}

fn is_one(expr: &Expr) -> bool {
    expr.as_number_literal_expr().is_some_and(|n| {
        matches!(&n.value, Number::Int(i) if i.as_u8() == Some(1))
            || matches!(n.value, Number::Float(f) if f.to_bits() == 1.0_f64.to_bits())
    })
}

fn is_math_exp(checker: &Checker<'_>, func: &Expr) -> bool {
    expr_head_name(func)
        .zip(checker.eager_head_binding_scope(func))
        .is_some_and(|(head, scope)| {
            let sem = checker.semantic();
            let mangled = head.id.starts_with('_') && head.id.contains("__");
            !(mangled && sem.current_scopes().any(|s| s.kind.is_class()))
                && sem.matches_qualified_name(func, &["math", "exp"])
                && checker.resolves_unambiguously_to_module(func, "math")
                && !checker.is_shadowed_by_active_type_param(&head.id, Some(scope))
                && !crate::rules::ambiguous_class_binding(checker, func)
                && sem.scopes[scope].get_all(&head.id).all(|id| {
                    let b = sem.binding(id);
                    b.as_any_import().is_none()
                        || b.statement(sem)
                            .is_some_and(|s| is_unconditional_in_scope(checker, scope, s))
                })
        })
}

fn in_debug(elements: &InterpolatedStringElements, range: TextRange) -> bool {
    elements.interpolations().any(|e| {
        e.debug_text.is_some() && e.expression.range().contains_range(range)
            || e.format_spec
                .as_deref()
                .is_some_and(|s| in_debug(&s.elements, range))
    })
}
