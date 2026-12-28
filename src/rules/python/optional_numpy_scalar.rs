use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprIf, UnaryOp, comparable::ComparableExpr};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/optional-numpy-scalar",
    name: "optional-numpy-scalar",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Convert NumPy and Python scalar floats with a single float call.",
};

pub fn check(checker: &mut Checker<'_>, branch: &ExprIf) {
    let (Expr::Call(item), Expr::Call(test)) = (branch.body.as_ref(), branch.test.as_ref()) else {
        return;
    };
    let Expr::Attribute(attr) = item.func.as_ref() else {
        return;
    };
    let [x, Expr::Attribute(ty)] = test.arguments.args.as_ref() else {
        return;
    };
    let Expr::Name(module) = ty.value.as_ref() else {
        return;
    };
    let sem = checker.semantic();
    if attr.attr.as_str() != "item"
        || !item.arguments.is_empty()
        || !test.arguments.keywords.is_empty()
        || !sem.match_builtin_expr(&test.func, "isinstance")
        || ty.attr.as_str() != "floating"
        || !matches!(module.id.as_str(), "np" | "numpy")
        || sem.resolve_name(module).is_some()
            && !super::module_member(checker, &test.arguments.args[1], "numpy", "floating")
    {
        return;
    }
    let value = attr.value.as_ref();
    let (message, fallback) = if ComparableExpr::from(value) == ComparableExpr::from(x) {
        (
            "float($X) already turns a NumPy float into a Python float and leaves a Python float alone. Write float($X) instead of branching on isinstance.",
            branch.orelse.as_ref(),
        )
    } else if let Expr::UnaryOp(neg) = value
        && neg.op == UnaryOp::USub
        && ComparableExpr::from(neg.operand.as_ref()) == ComparableExpr::from(x)
    {
        let fallback = match branch.orelse.as_ref() {
            Expr::Call(c)
                if c.arguments.keywords.is_empty() && sem.match_builtin_expr(&c.func, "float") =>
            {
                let [arg] = c.arguments.args.as_ref() else {
                    return;
                };
                arg
            }
            other => other,
        };
        (
            "float(-$X) already turns a NumPy float into a Python float and leaves a Python float alone. Write float(-$X) instead of branching on isinstance.",
            fallback,
        )
    } else {
        return;
    };
    if ComparableExpr::from(value) != ComparableExpr::from(fallback) {
        return;
    }
    let fix = (sem.has_builtin_binding("float")
        && !checker
            .indexer()
            .comment_ranges()
            .intersects(branch.range())
        && !matches!(value, Expr::Yield(_) | Expr::YieldFrom(_)))
    .then(|| {
        let replacement = format!("float({})", super::render(checker, value));
        Fix::unsafe_edit(Edit::range_replacement(replacement, branch.range()))
    });
    checker.report_full(
        &RULE,
        RULE.severity,
        branch.range(),
        message.replace("$X", checker.slice(x)),
        fix,
    );
}
