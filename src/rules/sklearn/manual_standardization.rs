use super::{called, has_call, numpy_call, same};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{CmpOp, Expr, ExprCall, Operator, Stmt};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/manual-standardization",
    name: "manual-standardization",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Use StandardScaler to center and scale columns.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let [Expr::Compare(condition), scale, one] = &*call.arguments.args else {
        return;
    };
    if !call.arguments.keywords.is_empty()
        || !matches!(checker.slice(one), "1" | "1.0")
        || !matches!(&*condition.ops, [CmpOp::Gt])
        || !matches!(&*condition.operands,[left,_] if same(left,scale))
        || !numpy_call(checker, call, "where")
    {
        return;
    }
    let range = match checker.semantic().current_expression_parent() {
        Some(Expr::BinOp(div))
            if div.op == Operator::Div
                && div.right.range() == call.range()
                && matches!(&*div.left,Expr::BinOp(sub) if sub.op==Operator::Sub) =>
        {
            div.range()
        }
        _ => {
            let Stmt::Assign(a) = checker.semantic().current_statement() else {
                return;
            };
            if a.value.range() != call.range()
                || !matches!(a.targets.as_slice(),[target] if same(target,scale))
            {
                return;
            }
            a.range()
        }
    };
    if checker
        .semantic()
        .current_statements()
        .any(|s| matches!(s,Stmt::FunctionDef(f) if has_call(&f.body,|c|called(c)==Some("std"))))
    {
        checker.report(
            &RULE,
            range,
            "StandardScaler centers columns, handles near-zero scales and stores mean_ and scale_ for new data.",
        );
    }
}
