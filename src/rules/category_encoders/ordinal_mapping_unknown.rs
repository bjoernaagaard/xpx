use super::{append_keyword, has_trivia, has_unpacking};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "category_encoders/ordinal-mapping-unknown",
    name: "ordinal-mapping-unknown",
    pack: Pack::CategoryEncoders,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Specify how ordinal mappings handle unknown categories.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let args = &call.arguments;
    if args
        .find_keyword("mapping")
        .is_none_or(|kw| kw.value.is_none_literal_expr())
        || args.find_keyword("handle_unknown").is_some()
        || args.keywords.iter().any(|kw| kw.arg.is_none())
    {
        return;
    }
    let fix = if has_unpacking(args) || has_trivia(checker, args) {
        None
    } else {
        append_keyword(checker, args, "handle_unknown=\"error\"")
    };
    checker.report_full(&RULE,RULE.severity,call.range(),
        "OrdinalEncoder silently codes categories missing from the mapping as -1. Pass handle_unknown=\"error\" or specify another policy.",fix);
}
