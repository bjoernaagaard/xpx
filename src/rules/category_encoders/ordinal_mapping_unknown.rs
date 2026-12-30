use crate::checker::Checker;
use crate::edits::{append_non_generator_argument, has_comment_or_continuation};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{has_keyword_unpacking, lists_every_argument};
use ruff_diagnostics::Fix;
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
        || has_keyword_unpacking(args)
    {
        return;
    }
    let fix = if !lists_every_argument(args) || has_comment_or_continuation(checker, args.range()) {
        None
    } else {
        append_non_generator_argument(checker, args, "handle_unknown=\"error\"")
            .map(Fix::unsafe_edit)
    };
    checker.report_full(&RULE,RULE.severity,call.range(),
        "OrdinalEncoder silently codes categories missing from the mapping as -1. Pass handle_unknown=\"error\" or specify another policy.",fix);
}
