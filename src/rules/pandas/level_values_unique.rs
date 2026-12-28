use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{ArgOrKeyword, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    has_comment, is_test_path, lists_every_argument, method_call, method_suffix_range, value_range,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/level-values-unique",
    name: "level-values-unique",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Read the unique values of an index level with `index.unique(level)`.",
};

/// Check `df.index.get_level_values("k").unique()` and `.nunique()`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) || !call.arguments.is_empty() {
        return;
    }
    let Some(method) = call.func.as_attribute_expr() else {
        return;
    };
    let Some((level_values, arguments)) = method_call(&method.value) else {
        return;
    };
    let mut levels = arguments.iter_source_order();
    let (Some(level), None) = (levels.next(), levels.next()) else {
        return;
    };
    if level_values.attr.as_str() != "get_level_values"
        || !lists_every_argument(arguments)
        || is_test_path(checker.path())
    {
        return;
    }
    let level = match level {
        ArgOrKeyword::Arg(level) => checker.slice(level),
        ArgOrKeyword::Keyword(level) => checker.slice(level),
    };
    let index = checker.slice(value_range(checker, level_values));
    let renamed = Edit::range_replacement("unique".to_string(), level_values.attr.range());
    let (rest, fix) = if method.attr.as_str() == "unique" {
        let fix = method_suffix_range(checker, call)
            .filter(|suffix| !has_comment(checker, *suffix))
            .map(|suffix| Fix::unsafe_edits(renamed, [Edit::range_deletion(suffix)]));
        ("", fix)
    } else {
        (".nunique()", Some(Fix::unsafe_edit(renamed)))
    };
    let message = format!(
        "get_level_values builds one value per row before {} runs. Write \
         {index}.unique({level}){rest}.",
        method.attr.as_str()
    );
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}
