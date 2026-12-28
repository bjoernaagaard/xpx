use ruff_python_ast::{Expr, ExprCall};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{Rewrite, is_dict_name, is_module_name, receiver_source, report_rewrite};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/replace-with-mapping",
    name: "replace-with-mapping",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Look values up with `map` instead of `replace`, which slows down with every key.",
};

/// Check `df["name"].replace(mapping)`, where the file shows that `mapping` is a dict.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let (Expr::Attribute(replace), [Expr::Name(mapping)], []) = (
        call.func.as_ref(),
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return;
    };
    let is_text_accessor = matches!(
        replace.value.as_ref(),
        Expr::Attribute(accessor) if accessor.attr.as_str() == "str"
    );
    if is_text_accessor
        || is_module_name(checker, &replace.value)
        || !is_dict_name(checker, &call.arguments.args[0])
    {
        return;
    }
    let mapping = mapping.id.as_str();
    let value = if mapping == "v" { "value" } else { "v" };
    let text = format!(
        "{}.map(lambda {value}: {mapping}.get({value}, {value}))",
        receiver_source(checker, call)
    );
    let message = format!(
        "replace takes longer with every key in the mapping. Write {text}, which keeps the values \
         and the dtype."
    );
    report_rewrite(checker, &RULE, call, message, Some(Rewrite::from(text)));
}
