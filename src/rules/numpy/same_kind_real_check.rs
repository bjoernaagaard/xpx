use super::numpy_attr;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/same-kind-real-check",
    name: "same-kind-real-check",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Check dtype.kind explicitly when validating real inputs.",
};

pub fn check(checker: &mut Checker<'_>, c: &ExprCall) {
    let args = &c.arguments;
    if !c.func.is_attribute_expr()
        || !args.find_keyword("casting").is_some_and(
            |k| matches!(&k.value,Expr::StringLiteral(s) if s.value.to_str()=="same_kind"),
        )
    {
        return;
    }
    if args.args.iter().any(|e| float_type(checker, e))
        || args
            .find_keyword("dtype")
            .is_some_and(|k| float_type(checker, &k.value))
    {
        checker.report(&RULE,c.range(),"Casting to float with casting='same_kind' accepts booleans. Check dtype.kind in 'iuf' before converting real inputs.");
    }
}

fn float_type(checker: &Checker<'_>, e: &Expr) -> bool {
    match e {
        Expr::StringLiteral(s) => matches!(
            s.value.to_str(),
            "float" | "float64" | "float32" | "f8" | "f4" | "double"
        ),
        Expr::Name(_) => checker.semantic().match_builtin_expr(e, "float"),
        Expr::Attribute(a) => {
            matches!(
                a.attr.as_str(),
                "float64" | "float32" | "float16" | "longdouble" | "double" | "floating"
            ) && numpy_attr(checker, e).is_some()
        }
        _ => false,
    }
}
