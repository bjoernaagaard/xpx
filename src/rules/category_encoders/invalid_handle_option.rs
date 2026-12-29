use super::handles_errors;
use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Arguments, Expr, ExprCall, Keyword};
use ruff_text_size::Ranged;
use ruff_text_size::TextRange;

pub static RULE: RuleMeta = RuleMeta {
    id: "category_encoders/invalid-handle-option",
    name: "invalid-handle-option",
    pack: Pack::CategoryEncoders,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Check which missing and unknown category options each encoder supports.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, name: &str) {
    let args = &call.arguments;
    let mut invalid = args.keywords.iter().filter(|kw| invalid_option(name, kw));
    let Some(first) = invalid.next() else { return };
    if handles_errors(checker) {
        return;
    }
    let second = invalid.next();
    if name == "HashingEncoder" {
        // HashingEncoder never accepted either keyword.
        checker.report_full(
            &RULE,
            RULE.severity,
            call.range(),
            "HashingEncoder accepts neither handle_unknown nor handle_missing. Remove these arguments to avoid TypeError.",
            drop_options(checker, args, first, second),
        );
        return;
    }
    let has_comment = checker
        .indexer()
        .comment_ranges()
        .intersects(first.value.range())
        || second.is_some_and(|kw| {
            checker
                .indexer()
                .comment_ranges()
                .intersects(kw.value.range())
        });
    let fix = (!has_comment).then(|| {
        let replace = |kw: &Keyword| Edit::range_replacement("\"value\"".into(), kw.value.range());
        Fix::unsafe_edits(replace(first), second.map(replace))
    });
    let message = format!(
        "{name} rejects {} at fit in category_encoders 2.10 and later. Use the default \"value\".",
        checker.slice(first)
    );
    checker.report_full(
        RULE.since("2.10"),
        RULE.severity,
        call.range(),
        message,
        fix,
    );
}

fn invalid_option(name: &str, kw: &Keyword) -> bool {
    let missing = match kw.arg.as_deref() {
        Some("handle_missing") => true,
        Some("handle_unknown") => false,
        _ => return false,
    };
    if name == "HashingEncoder" {
        return true;
    }
    let Expr::StringLiteral(lit) = &kw.value else {
        return false;
    };
    let value = lit.value.to_str();
    if matches!(value, "error" | "return_nan" | "value") || value.contains('{') {
        return false;
    }
    match name {
        "CatBoostEncoder" | "CountTargetEncoder" | "GLMMEncoder" | "JamesSteinEncoder"
        | "LeaveOneOutEncoder" | "MEstimateEncoder" | "QuantileEncoder" | "SummaryEncoder"
        | "WOEEncoder" | "OrdinalEncoder" | "TargetEncoder" => true,
        "BackwardDifferenceEncoder"
        | "BaseNEncoder"
        | "BinaryEncoder"
        | "GrayEncoder"
        | "HelmertEncoder"
        | "PolynomialEncoder"
        | "SumEncoder" => value != "indicator",
        "OneHotEncoder" | "MultiHotEncoder" => {
            value != "indicator" && !(missing && value == "ignore")
        }
        "RankHotEncoder" => !(missing && value == "ignore"),
        _ => false,
    }
}

fn drop_options(
    checker: &Checker<'_>,
    args: &Arguments,
    first: &Keyword,
    second: Option<&Keyword>,
) -> Option<Fix> {
    let remove = |kw| remove_keyword_argument(args, kw, checker.tokens(), checker.source());
    let a = remove(first)?;
    let Some(second) = second else {
        return Some(Fix::unsafe_edit(a));
    };
    let b = remove(second)?;
    if a.end() <= b.start() {
        return Some(Fix::unsafe_edits(a, [b]));
    }
    // Both options own the same comma. Delete through the next argument after `second` instead.
    let end = args
        .iter_source_order()
        .find(|arg| arg.start() > second.start())
        .map_or_else(
            || args.end() - ruff_text_size::TextSize::new(1),
            |arg| arg.start(),
        );
    if first.start() > end {
        return None;
    }
    let range = TextRange::new(first.start(), end);
    if checker.indexer().comment_ranges().intersects(range) {
        return None;
    }
    Some(Fix::unsafe_edit(Edit::range_deletion(range)))
}
