use ruff_python_ast::helpers::is_const_true;
use ruff_python_ast::{ArgOrKeyword, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/ufunc-where-without-out",
    name: "ufunc-where-without-out",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Supply an initialized output buffer for masked ufunc calls.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(mask) = call.arguments.find_keyword("where") else {
        return;
    };
    if is_const_true(&mask.value)
        || call.arguments.find_keyword("out").is_some()
        || call
            .arguments
            .iter_source_order()
            .any(ArgOrKeyword::is_variadic)
        || !checker.resolves_unambiguously_to_module(&call.func, "numpy")
    {
        return;
    }
    let Some(name) = checker.semantic().resolve_qualified_name(&call.func) else {
        return;
    };
    let inputs = match name.segments() {
        [
            "numpy",
            "absolute" | "exp" | "expm1" | "isfinite" | "log" | "log1p" | "sqrt",
        ] => 1,
        ["numpy", "add" | "divide" | "multiply" | "true_divide"] => 2,
        _ => return,
    };
    if call.arguments.args.len() == inputs {
        checker.report(
            &RULE,
            mask.range(),
            "Where the mask is false, this ufunc can leave output entries uninitialized. Supply an initialized out= buffer if those entries are used.",
        );
    }
}
