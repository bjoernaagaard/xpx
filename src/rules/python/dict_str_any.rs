use ruff_python_ast::{Expr, ExprSubscript, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/dict-str-any",
    name: "dict-str-any",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Replace unstructured mapping types in function signatures with named fields.",
};

const MESSAGE: &str = "$TYPE in a signature hides which keys and values the function works with. Name the fields in a NamedTuple, or in a TypedDict when the value has to stay a dict, and pass that.";

pub fn check(checker: &mut Checker<'_>, sub: &ExprSubscript) {
    let Stmt::FunctionDef(func) = checker.semantic().current_statement() else {
        return;
    };
    let Expr::Tuple(args) = sub.slice.as_ref() else {
        return;
    };
    let [Expr::Name(key), value] = args.elts.as_slice() else {
        return;
    };
    if key.id != "str"
        || type_name(value) != Some("Any")
        || !matches!(
            type_name(&sub.value),
            Some("dict" | "Dict" | "Mapping" | "MutableMapping")
        )
    {
        return;
    }
    let includes = |annotation: &Expr| annotation.range().contains_range(sub.range());
    if !func.returns.as_deref().is_some_and(includes)
        && !func
            .parameters
            .iter()
            .any(|p| p.annotation().is_some_and(includes))
    {
        return;
    }
    let message = MESSAGE.replace("$TYPE", checker.slice(sub));
    checker.report(&RULE, sub.range(), message);
}

// The spec permits the literal prefixes typing. and t. in signatures.
fn type_name(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Name(n) => Some(&n.id),
        Expr::Attribute(a) if matches!(a.value.as_ref(),Expr::Name(n) if matches!(n.id.as_str(),"typing"|"t")) => {
            Some(&a.attr)
        }
        _ => None,
    }
}
