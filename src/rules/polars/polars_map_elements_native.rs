use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-map-elements-native",
    name: "polars-map-elements-native",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use native Polars arithmetic instead of an addition lambda.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::edits::expression_edit;
    use crate::rules::polars::typed::{ELEMENT, LiteralKind, instances, scalar};
    use ruff_diagnostics::Fix;
    use ruff_python_ast::{Expr, ExprCall, Operator};
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall, receiver: &Expr) {
        let Some(Expr::Lambda(lambda)) = call.arguments.args.first() else {
            return;
        };
        let Some(param) = crate::rules::pandas::single_parameter(lambda) else {
            return;
        };
        let Expr::BinOp(add) = &*lambda.body else {
            return;
        };
        if add.op != Operator::Add
            || !matches!(&*add.left, Expr::Name(n) if n.id == param)
            || !matches!(
                scalar(&add.right),
                Some(LiteralKind::Integer | LiteralKind::Float)
            )
        {
            return;
        }
        let Some(evidence) = instances(checker, receiver, ELEMENT) else {
            return;
        };
        let mut diagnostic = checker.diagnostic(
            &RULE,
            call.range(),
            "map_elements runs Python for each value. Use native Polars addition instead.",
        );
        diagnostic.evidence = evidence;
        if !checker.indexer().comment_ranges().intersects(call.range()) {
            let value = checker.slice(receiver);
            let number = checker.slice(&*add.right);
            let replacement = match receiver {
                Expr::Name(_) | Expr::Call(_) | Expr::Attribute(_) | Expr::Subscript(_) => {
                    format!("({value} + {number})")
                }
                _ => format!("(({value}) + {number})"),
            };
            diagnostic.fix = Some(Fix::unsafe_edit(expression_edit(
                checker,
                call.range(),
                replacement,
            )));
        }
        checker.emit(diagnostic);
    }
}
