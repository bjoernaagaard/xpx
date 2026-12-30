use ruff_python_ast::{Expr, ExprAttribute, ExprContext};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "python/temporary-directory-discarded-owner",
    name: "temporary-directory-discarded-owner",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Keep the TemporaryDirectory owner alive when using its name.",
};

pub fn check(checker: &mut Checker<'_>, attr: &ExprAttribute) {
    let Expr::Call(call) = attr.value.as_ref() else {
        return;
    };
    if !matches!(attr.ctx, ExprContext::Load)
        || has_keyword_unpacking(&call.arguments)
        || call.arguments.args.iter().any(Expr::is_starred_expr)
        || call.arguments.find_keyword("delete").is_some_and(
            |keyword| !matches!(&keyword.value, Expr::BooleanLiteral(value) if value.value),
        )
        || !checker
            .semantic()
            .matches_qualified_name(&call.func, &["tempfile", "TemporaryDirectory"])
        || !checker.resolves_unambiguously_to_module(&call.func, "tempfile")
    {
        return;
    }
    checker.report(
        &RULE,
        attr.range(),
        "Taking only .name discards the TemporaryDirectory owner. The directory may already be gone when used. Keep the owner or use a with block.",
    );
}
