use ruff_python_ast::{CmpOp, Expr};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{Rewrite, ValueCallback, column_expression, receiver_source, report_rewrite};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/apply-comparison",
    name: "apply-comparison",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Compare the whole column, or use `isin`, instead of comparing one value at a time.",
};

pub(super) fn check<'a>(checker: &mut Checker<'a>, site: &ValueCallback<'a>) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(lambda) = site.lambda else {
        return;
    };
    let Expr::Compare(compare) = lambda.body else {
        return;
    };
    let ([op], [value, other]) = (compare.ops.as_ref(), compare.operands.as_ref()) else {
        return;
    };
    if !lambda.is_parameter(value) || lambda.mentions_parameter(other) {
        return;
    }

    let column = receiver_source(checker, site.call);
    let (kind, shown, text) = match op {
        CmpOp::Is | CmpOp::IsNot => return,
        CmpOp::In | CmpOp::NotIn => {
            // `v in "abc"` looks for a part of a text, which `isin` does not do.
            if matches!(
                other,
                Expr::StringLiteral(_) | Expr::BytesLiteral(_) | Expr::FString(_)
            ) {
                return;
            }
            let isin = format!("{column}.isin({})", checker.slice(other));
            if *op == CmpOp::In {
                ("membership test", isin.clone(), isin)
            } else {
                ("membership test", format!("~{isin}"), format!("(~{isin})"))
            }
        }
        _ => {
            let (text, _) = lambda.body_on_column(checker, column);
            let text = column_expression(checker, site.call, lambda.body, text);
            ("comparison", text.clone(), text)
        }
    };
    let message = format!("A {kind} per value runs in Python. Write {shown} on the whole column.");
    report_rewrite(
        checker,
        &RULE,
        site.call,
        message,
        Some(Rewrite::from(text)),
    );
}
