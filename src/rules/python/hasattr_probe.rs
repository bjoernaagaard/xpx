use ruff_python_ast::{Expr, ExprCall, comparable::ComparableExpr};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/hasattr-probe",
    name: "hasattr-probe",
    pack: Pack::Python,
    severity: Severity::Info,
    fix_safety: FixSafety::None,
    summary: "Use a canonical attribute instead of branching between legacy attribute aliases with hasattr.",
};

const FALLBACK: &str = "Branching on hasattr($OBJ, $STR) between two attributes keeps a legacy attribute alias alive. Read one canonical attribute name when the attribute is always available.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let [obj, key] = call.arguments.args.as_ref() else {
        return;
    };
    if !call.arguments.keywords.is_empty()
        || !checker.semantic().match_builtin_expr(&call.func, "hasattr")
    {
        return;
    }
    let Expr::StringLiteral(s) = key else {
        return;
    };
    if s.value.is_implicit_concatenated() || checker.slice(key).contains('\\') {
        return;
    }
    if let Some(Expr::If(branch)) = checker.semantic().current_expression_parent()
        && branch.test.range() == call.range()
        && let (Expr::Attribute(first), Expr::Attribute(other)) =
            (branch.body.as_ref(), branch.orelse.as_ref())
        && s.value.to_str() == first.attr.as_str()
        && ComparableExpr::from(obj) == ComparableExpr::from(first.value.as_ref())
        && ComparableExpr::from(obj) == ComparableExpr::from(other.value.as_ref())
    {
        let msg = FALLBACK
            .replace("$OBJ", checker.slice(obj))
            .replace("$STR", checker.slice(key));
        checker.report(&RULE, branch.range(), msg);
    }
}
