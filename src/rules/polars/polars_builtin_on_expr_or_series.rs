use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-builtin-on-expr-or-series",
    name: "polars-builtin-on-expr-or-series",
    pack: Pack::Polars,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use expression methods instead of Python builtins on Polars expressions.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::rules::polars::typed::{instances, method_fix};
    use ruff_python_ast::{ExprCall, ExprName};
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &ExprName) {
        let [receiver] = &*call.arguments.args else {
            return;
        };
        if !call.arguments.keywords.is_empty()
            || checker.semantic().resolve_builtin_symbol(&call.func) != Some(name.id.as_str())
            || !checker.facts().is_some_and(|facts| facts.is_builtin(name))
            || checker
                .semantic()
                .current_scopes()
                .any(ruff_python_semantic::Scope::uses_star_imports)
        {
            return;
        }
        let Some(evidence) = instances(checker, receiver, &["Expr"]) else {
            return;
        };
        let builtin = name.id.as_str();
        let method = if builtin == "sorted" { "sort" } else { builtin };
        let mut diagnostic = checker.diagnostic(
            &RULE,
            call.range(),
            format!("Python's {builtin} cannot size or iterate a Polars expression. Use .{method}() instead."),
        );
        diagnostic.evidence = evidence;
        diagnostic.fix = method_fix(checker, call, receiver, method);
        checker.emit(diagnostic);
    }
}
