use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::{has_comment, in_f_string};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;

use super::is_import;

pub static RULE: RuleMeta = RuleMeta {
    id: "dagster/deprecated-compute-kind",
    name: "deprecated-compute-kind",
    pack: Pack::Dagster,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace deprecated `compute_kind` with `kinds` on `@asset` and `@multi_asset`.",
};

const ASSET_MESSAGE: &str = "`compute_kind` is deprecated; use `kinds={...}` instead.";
const ASSET_UNSAFE_VALUE_MESSAGE: &str = "`compute_kind` is deprecated; use `kinds={...}` instead (note: kind values must be 1–63 ASCII `[A-Za-z0-9_.-]` characters).";
const MULTI_ASSET_MESSAGE: &str = "`compute_kind` is deprecated on `@multi_asset`; pass `kinds={...}` on each `AssetSpec` or `AssetOut` instead.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(kw) = call.arguments.find_keyword("compute_kind") else {
        return;
    };
    if kw.value.is_none_literal_expr() {
        return;
    }
    let sem = checker.semantic();
    if sem.in_annotation() || sem.in_type_alias_value() {
        return;
    }

    if is_import(checker, &call.func, &["dagster", "asset"]) {
        if !is_valid_kind_literal(&kw.value) {
            checker.report(&RULE, kw.range(), ASSET_UNSAFE_VALUE_MESSAGE);
            return;
        }
        let can_fix = call.arguments.find_keyword("kinds").is_none()
            && call.arguments.find_keyword("tags").is_none()
            && !has_keyword_unpacking(&call.arguments)
            && !has_comment(checker, kw.range())
            && !in_f_string(checker);
        if can_fix {
            let replacement = format!("kinds={{{}}}", checker.slice(kw.value.range()));
            let fix = Fix::unsafe_edit(Edit::range_replacement(replacement, kw.range()));
            checker.report_with_fix(&RULE, kw.range(), ASSET_MESSAGE, fix);
        } else {
            checker.report(&RULE, kw.range(), ASSET_MESSAGE);
        }
    } else if is_import(checker, &call.func, &["dagster", "multi_asset"]) {
        checker.report(&RULE, kw.range(), MULTI_ASSET_MESSAGE);
    }
}

fn is_valid_kind_literal(expr: &Expr) -> bool {
    let Expr::StringLiteral(string) = expr else {
        return false;
    };
    let value = string.value.to_str();
    (1..=63).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}
