use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, comparable::ComparableExpr};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/hasattr-probe",
    name: "hasattr-probe",
    pack: Pack::Python,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Use a canonical attribute or a typed interface instead of probing with hasattr.",
};

const FALLBACK: &str = "Branching on hasattr($OBJ, $STR) between two attributes keeps a legacy attribute alias alive. Read one canonical attribute name.";
const PROBE: &str = "Probing hasattr($OBJ, $STR) hides the object contract behind string duck-typing. If the attribute is required, declare it in a typed interface or typing.Protocol. Keep hasattr when availability is determined at runtime, because isinstance with a @runtime_checkable Protocol can give a different answer.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let [obj, key] = call.arguments.args.as_ref() else {
        return;
    };
    if !call.arguments.keywords.is_empty()
        || !checker.semantic().match_builtin_expr(&call.func, "hasattr")
    {
        return;
    }
    match key {
        Expr::StringLiteral(s) if !s.value.is_implicit_concatenated() => {}
        Expr::FString(s) if !s.value.is_implicit_concatenated() => {}
        _ => return,
    }
    if let Some(Expr::If(branch)) = checker.semantic().current_expression_parent()
        && branch.test.range() == call.range()
        && let (Expr::Attribute(first), Expr::Attribute(other), Expr::StringLiteral(s)) =
            (branch.body.as_ref(), branch.orelse.as_ref(), key)
        && s.value.to_str() == first.attr.as_str()
        && !checker.slice(key).contains('\\')
        && ComparableExpr::from(obj) == ComparableExpr::from(first.value.as_ref())
        && ComparableExpr::from(obj) == ComparableExpr::from(other.value.as_ref())
    {
        let msg = FALLBACK
            .replace("$OBJ", checker.slice(obj))
            .replace("$STR", checker.slice(key));
        let fix = (!checker
            .indexer()
            .comment_ranges()
            .intersects(branch.range()))
        .then(|| {
            Fix::unsafe_edit(Edit::range_replacement(
                super::render(checker, &branch.body),
                branch.range(),
            ))
        });
        checker.report_full(&RULE, RULE.severity, branch.range(), msg, fix);
    } else if !super::test_path(checker.path()) {
        let msg = PROBE
            .replace("$OBJ", checker.slice(obj))
            .replace("$STR", checker.slice(key));
        checker.report(&RULE, call.range(), msg);
    }
}
