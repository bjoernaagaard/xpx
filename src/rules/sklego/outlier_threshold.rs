use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number};
use ruff_text_size::Ranged;

use super::{model_name, positive_decimal};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/outlier-threshold",
    name: "outlier-threshold",
    pack: Pack::Sklego,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Check reconstruction thresholds and mixture model inlier shares.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let args = &call.arguments;
    if args.keywords.iter().any(|kw| kw.arg.is_none())
        || args.args.iter().any(Expr::is_starred_expr)
    {
        return;
    }
    if matches!(name, "PCAOutlierDetection" | "UMAPOutlierDetection") {
        if args.find_argument_value("threshold", 1).is_none() && !inside_search(checker) {
            let message = format!(
                "{name} has no default threshold, and fit raises ValueError \"The `threshold` value cannot be `None`.\" Pass threshold=."
            );
            checker.report(&RULE, call.range(), message);
        }
        return;
    }

    if args.find_argument_value("method", 1).is_some_and(
        |value| !matches!(value, Expr::StringLiteral(s) if s.value.to_str() == "quantile"),
    ) {
        return;
    }
    let Some(value) = args.find_argument_value("threshold", 0) else {
        return;
    };
    let Expr::NumberLiteral(number) = value else {
        return;
    };
    let text = checker.slice(value);
    if small_share(text) && matches!(number.value, Number::Float(_)) {
        let range = if args.find_keyword("threshold").is_some() {
            value.range()
        } else {
            call.range()
        };
        let fix = Fix::unsafe_edit(Edit::insertion("1 - ".into(), value.start()));
        let message = format!(
            "{name} with method=\"quantile\" keeps the share threshold of the training rows as inliers, so a threshold below 0.5 flags more than half of them. 0.05 flagged 380 of 400 training rows, where 0.95 flagged 20. Pass 1 minus the share of outliers."
        );
        checker.report_with_fix(&RULE, range, message, fix);
    } else if (positive_decimal(checker, value) && text != "1")
        || (matches!(number.value, Number::Float(_)) && above_one(text))
    {
        let message = format!(
            "{name} with method=\"quantile\" reads threshold as a share between 0 and 1, and fit raises ValueError on a larger number. Pass a share, or method=\"stddev\" to count standard deviations."
        );
        checker.report(&RULE, call.range(), message);
    }
}

fn inside_search(checker: &Checker<'_>) -> bool {
    checker
        .semantic()
        .current_expressions()
        .skip(1)
        .any(|expr| {
            let Expr::Call(call) = expr else { return false };
            model_name(checker, call)
                .is_some_and(|name| name.ends_with("SearchCV") || name.ends_with("clone"))
        })
}

fn small_share(text: &str) -> bool {
    let Some(digits) = text.strip_prefix("0.").or_else(|| text.strip_prefix('.')) else {
        return false;
    };
    matches!(digits.as_bytes().first(), Some(b'0'..=b'4'))
        && digits.bytes().all(|b| b.is_ascii_digit())
}

fn above_one(text: &str) -> bool {
    let Some((whole, fraction)) = text.split_once('.') else {
        return false;
    };
    !whole.is_empty()
        && !whole.starts_with('0')
        && whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
        && (whole != "1" || fraction.bytes().any(|b| b != b'0'))
}
