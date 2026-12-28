use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall, Operator, Stmt, UnaryOp, helpers::any_over_expr};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/expm1-over-rate",
    name: "expm1-over-rate",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Use scipy.special.exprel for a finite result at zero rate.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let [arg] = &*call.arguments.args else {
        return;
    };
    if !call.arguments.keywords.is_empty() {
        return;
    }
    let Some((product, dt)) = super::binary(arg, Operator::Mult) else {
        return;
    };
    let Some((Expr::UnaryOp(sign), rate)) = super::binary(product, Operator::Mult) else {
        return;
    };
    if sign.op != UnaryOp::USub
        || !super::two(checker, &sign.operand)
        || !["numpy", "math"]
            .iter()
            .any(|module| super::module_member(checker, &call.func, module, "expm1"))
    {
        return;
    }
    let stmt = checker.semantic().current_statement();
    let value = match stmt {
        Stmt::Assign(a) => Some(&*a.value),
        Stmt::AnnAssign(a) => a.value.as_deref(),
        Stmt::Return(r) => r.value.as_deref(),
        _ => None,
    };
    let Some(value) = value else {
        return;
    };
    if any_over_expr(value, |expr| {
        let denominator = super::binary(expr, Operator::Div)
            .and_then(|(_, den)| super::binary(den, Operator::Mult));
        matches!(denominator, Some((factor, other)) if super::two(checker, factor) && super::same(other, rate))
    }) {
        let rate = checker.slice(rate);
        let dt = checker.slice(dt);
        checker.report(
            &RULE,
            call.range(),
            format!(
                "Dividing by 2 * {rate} fails at zero. Use {dt} * scipy.special.exprel(-2 \
                 * {rate} * {dt}), which equals {dt} at zero."
            ),
        );
    }
}
