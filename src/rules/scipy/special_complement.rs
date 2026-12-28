use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprBinOp, ExprCall, Number, Operator, token::parenthesized_range};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/special-complement",
    name: "special-complement",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use complementary SciPy special functions to avoid cancellation.",
};

pub fn check(checker: &mut Checker<'_>, bin: &ExprBinOp) {
    let plus = bin.op == Operator::Add;
    let (one, call) = match (&*bin.left, &*bin.right) {
        (Expr::NumberLiteral(n), Expr::Call(c)) => (n, c),
        (Expr::Call(c), Expr::NumberLiteral(n)) if plus => (n, c),
        _ => return,
    };
    match checker.slice(one) {
        "1" | "1.0" => {}
        "1." if !plus => {}
        _ => return,
    }
    let Some(name) = checker.semantic().resolve_qualified_name(&call.func) else {
        return;
    };
    let ["scipy", "special", member] = name.segments() else {
        return;
    };
    if matches!(&*call.func,Expr::Name(n) if n.id.as_str()!=*member)
        || super::has_comment(checker, bin)
        || !checker.resolves_unambiguously_to_module(&call.func, "scipy")
    {
        return;
    }
    let target = match (bin.op, *member) {
        (Operator::Sub, "erf") => "erfc",
        (Operator::Sub, "erfc") => "erf",
        (Operator::Sub, "gammainc") => "gammaincc",
        (Operator::Sub, "gammaincc") => "gammainc",
        (Operator::Sub, "betainc") => "betaincc",
        (Operator::Sub, "ndtr" | "expit") => *member,
        (Operator::Add, "erf") if call.func.is_attribute_expr() => "erfc",
        _ => return,
    };
    let args = if plus || target == *member {
        let Some(arg) = negatable_argument(checker, call) else {
            return;
        };
        format!("(-{arg})")
    } else {
        checker.slice(&call.arguments).to_owned()
    };
    let fix = super::existing_replacement(checker, call, "scipy.special", target).map(|func| {
        let mut range = bin.range();
        if let Some(Expr::BinOp(parent)) = checker.semantic().current_expression_parent()
            && let Some(group) = parenthesized_range(bin.into(), parent.into(), checker.tokens())
            && !super::has_comment(checker, group)
        {
            range = group;
        }
        Fix::unsafe_edit(super::call_edit(checker, range, format!("{func}{args}")))
    });
    let op = bin.op.as_str();
    checker.report_full(
        &RULE,RULE.severity,bin.range(),
        format!("Computing 1 {op} {member} can lose all precision for small results. Use scipy.special.{target}{args}."),
        fix,
    );
}

fn negatable_argument<'a>(checker: &Checker<'a>, call: &ExprCall) -> Option<&'a str> {
    let [arg] = &*call.arguments.args else {
        return None;
    };
    if !call.arguments.keywords.is_empty() {
        return None;
    }
    if let Some(range) = parenthesized_range(arg.into(), (&call.arguments).into(), checker.tokens())
    {
        return Some(checker.slice(range));
    }
    let allowed = match arg {
        Expr::Name(_) | Expr::Attribute(_) | Expr::Call(_) | Expr::Subscript(_) => true,
        Expr::NumberLiteral(n) => matches!(n.value, Number::Int(_) | Number::Float(_)),
        Expr::BinOp(b) => matches!(b.op, Operator::Mult | Operator::Div | Operator::Pow),
        _ => false,
    };
    allowed.then(|| checker.slice(arg))
}
