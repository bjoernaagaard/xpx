use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::parenthesized_range;
use ruff_python_ast::{Expr, ExprCall, Number, Operator};
use ruff_text_size::Ranged;
use ruff_text_size::TextRange;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/ppf-of-complement",
    name: "ppf-of-complement",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use inverse tail functions before subtracting small probabilities from one.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(Expr::BinOp(sub)) = call.arguments.args.first() else {
        return;
    };
    if sub.op != Operator::Sub
        || !matches!(checker.slice(&*sub.left), "1" | "1." | "1.0")
        || !small_or_variable(checker, &sub.right)
        || super::has_comment(checker, call)
    {
        return;
    }
    let prob = parenthesized_range((&*sub.right).into(), sub.into(), checker.tokens())
        .unwrap_or_else(|| sub.right.range());
    if let Expr::Attribute(attr) = &*call.func
        && matches!(attr.attr.as_str(), "ppf" | "isf")
    {
        let method = attr.attr.as_str();
        if !super::distribution_matches(checker, &attr.value, |dist| measured(method, dist)) {
            return;
        }
        let inverse = if method == "ppf" { "isf" } else { "ppf" };
        checker.report_with_fix(&RULE,call.range(),
            format!("Subtracting a small probability from one loses precision. Use {inverse} on the probability directly."),
            Fix::unsafe_edits(Edit::range_replacement(inverse.into(),attr.attr.range()),
                [Edit::range_deletion(TextRange::new(sub.start(),prob.start()))]));
    } else if call.arguments.len() == 1
        && checker
            .semantic()
            .matches_qualified_name(&call.func, &["scipy", "special", "ndtri"])
        && checker.resolves_unambiguously_to_module(&call.func, "scipy")
    {
        let replacement = format!("(-{}({}))", checker.slice(&*call.func), checker.slice(prob));
        checker.report_with_fix(
            &RULE,
            call.range(),
            "Use -ndtri(p) to avoid rounding a small probability away in 1 - p.",
            Fix::unsafe_edit(Edit::range_replacement(replacement, call.range())),
        );
    }
}

// The spec uses the written exponent (e-7 through e-99), not the rounded float value.
fn small_or_variable(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::NumberLiteral(n) = expr else {
        return true;
    };
    matches!(n.value, Number::Float(_))
        && checker
            .slice(expr)
            .rsplit_once(['e', 'E'])
            .and_then(|(_, exponent)| exponent.strip_prefix('-'))
            .is_some_and(|digits| {
                matches!(
                    digits.as_bytes(),
                    [b'7'..=b'9'] | [b'0', b'7'..=b'9'] | [b'1'..=b'9', b'0'..=b'9']
                )
            })
}

fn measured(method: &str, dist: &str) -> bool {
    match dist {
        "norm" | "t" | "chi2" | "gamma" | "expon" | "logistic" | "lognorm" | "cauchy"
        | "laplace" | "beta" => true,
        "pareto" => method == "ppf",
        "f" => method == "isf",
        _ => false,
    }
}
