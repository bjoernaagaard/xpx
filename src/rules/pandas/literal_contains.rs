use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::last_argument_end;

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/literal-contains",
    name: "literal-contains",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass `regex=False` to `str.contains` when the pattern is plain text.",
};

/// Check `df["s"].str.contains("ta_")`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let ([pattern], Expr::Attribute(contains)) = (call.arguments.args.as_ref(), call.func.as_ref())
    else {
        return;
    };
    let is_column_method =
        matches!(contains.value.as_ref(), Expr::Attribute(attr) if attr.attr.as_str() == "str");
    let leaves_regex_open = call.arguments.keywords.iter().all(|keyword| {
        !matches!(
            keyword.arg.as_deref(),
            None | Some("regex" | "flags" | "pat")
        )
    });
    if !is_column_method || !leaves_regex_open || !is_plain_text(checker, pattern) {
        return;
    }
    let fix = last_argument_end(checker, &call.arguments)
        .map(|end| Fix::unsafe_edit(Edit::insertion(", regex=False".to_string(), end)));
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "This pattern is plain text, so the regex engine is not needed. Pass regex=False.",
        fix,
    );
}

/// Returns `true` for a text without a prefix that has no regular expression character.
fn is_plain_text(checker: &Checker<'_>, pattern: &Expr) -> bool {
    if !pattern.is_string_literal_expr() {
        return false;
    }
    let source = checker.slice(pattern);
    ['"', '\''].iter().any(|quote| {
        source
            .strip_prefix(*quote)
            .and_then(|text| text.strip_suffix(*quote))
            .is_some_and(|text| {
                text.chars()
                    .all(|c| c.is_ascii_alphanumeric() || " _,:;@#%&=/<>!~-".contains(c))
            })
    })
}
