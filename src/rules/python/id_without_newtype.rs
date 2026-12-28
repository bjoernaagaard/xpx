use ruff_python_ast::{Expr, StmtFunctionDef};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/id-without-newtype",
    name: "id-without-newtype",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Distinguish plain ID parameters with NewType.",
};

const MESSAGE: &str = "$NAME takes two or more IDs typed as plain str or int, so a caller can swap them without a type error. Give each kind of ID its own NewType, such as UserId = NewType(\"UserId\", str).";

pub fn check(checker: &mut Checker<'_>, func: &StmtFunctionDef) {
    let mut ids = func.parameters.iter_non_variadic_params().filter(|p| {
        let name = p.name().as_str();
        (name == "id" || name.len() > 3 && name.ends_with("_id"))
            && matches!(p.annotation(),Some(Expr::Name(n)) if matches!(n.id.as_str(),"int"|"str"))
    });
    if ids.nth(1).is_some() && !checker.module_body().iter().any(super::imports_hamilton) {
        let range = super::definition_range(
            checker,
            func.range(),
            &func.decorator_list,
            func.name.start(),
        );
        checker.report(&RULE, range, MESSAGE.replace("$NAME", func.name.as_str()));
    }
}
