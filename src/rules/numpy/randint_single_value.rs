use super::{argument_range, numpy_attr, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/randint-single-value",
    name: "randint-single-value",
    pack: Pack::Numpy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid an exclusive upper bound that leaves only zero.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let Some(func) = call.func.as_attribute_expr() else {
        return;
    };
    let args = &call.arguments;
    if name == "randint" {
        if numpy_attr(checker, &func.value).is_none_or(|a| a.attr.as_str() != "random") {
            return;
        }
    } else if args.find_keyword("endpoint").is_some()
        || args.keywords.iter().any(|k| k.arg.is_none())
        || checker
            .semantic()
            .resolve_qualified_name(&func.value)
            .is_some()
    {
        return;
    }
    let (range, replacement) = match &*args.args {
        [low, high, ..] if checker.slice(low) == "0" && checker.slice(high) == "1" => {
            (high.range(), "2")
        }
        [bound]
            if checker.slice(bound) == "1"
                && (args.keywords.is_empty()
                    || (args.keywords.len() == 1 && args.find_keyword("size").is_some())) =>
        {
            (argument_range(checker, bound, args), "0, 2")
        }
        _ => return,
    };
    checker.report_full(
        &RULE,RULE.severity,call.range(),
        "The upper bound is exclusive, so this always returns zero. Use bounds 0 and 2 to draw zero or one.",
        unsafe_replacement(checker,range,replacement.to_owned()),
    );
}
