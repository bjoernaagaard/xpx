use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{expected_to_raise, member};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "mapie/alpha-as-confidence-level",
    name: "alpha-as-confidence-level",
    pack: Pack::Mapie,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass coverage instead of miscoverage as the confidence level.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let args = &call.arguments;
    if let Some(kw) = args.find_keyword("confidence_level") {
        let value = &kw.value;
        let source = checker.slice(value);
        let (severity, fix, message) = if value.is_number_literal_expr() && percent(source) {
            if expected_to_raise(checker) {
                return;
            }
            let fix = (source.len() == 2 && !source.contains('.'))
                .then(|| Fix::unsafe_edit(Edit::insertion("0.".into(), value.start())));
            (
                Severity::Error,
                fix,
                "confidence_level must be a fraction between 0 and 1. Use 0.9 for 90 percent.",
            )
        } else if value.is_name_expr()
            && (alpha(source) || matches!(source, "delta" | "deltas" | "DELTA" | "DELTAS"))
        {
            (
                Severity::Warning,
                None,
                "confidence_level is the share to cover. Pass one minus the miscoverage rate for each level.",
            )
        } else if conformal(checker, call) {
            let Some(fix) = complement(checker, value) else {
                return;
            };
            (
                Severity::Warning,
                Some(fix),
                "This looks like a miscoverage rate. Pass one minus each alpha as confidence_level.",
            )
        } else {
            return;
        };
        checker.report_full(&RULE, severity, kw.range(), message, fix);
    } else if args.keywords.is_empty()
        && matches!(args.args.len(), 3 | 5)
        && let Some(v) = args.args.last()
        && (small(checker, v) || (v.is_name_expr() && alpha(checker.slice(v))))
        && matches!(
            member(checker, &call.func),
            Some("regression_mwi_score" | "coverage_width_based")
        )
    {
        checker.report_with_fix(
            &RULE,
            call.range(),
            "MAPIE 1.0 takes confidence_level here. Pass 1 - alpha.",
            Fix::unsafe_edit(Edit::insertion("1 - ".into(), v.start())),
        );
    }
}

fn alpha(name: &str) -> bool {
    matches!(name, "alpha" | "alphas" | "ALPHA" | "ALPHAS")
        || (name.len() > 6 && (name.starts_with("alpha_") || name.starts_with("ALPHA_")))
}

fn percent(source: &str) -> bool {
    let whole = if let Some((whole, fraction)) = source.split_once('.') {
        if !fraction.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        whole
    } else {
        source
    };
    !matches!(whole, "" | "1")
        && !whole.starts_with('0')
        && whole.bytes().all(|b| b.is_ascii_digit())
}

fn small(checker: &Checker<'_>, value: &Expr) -> bool {
    let digits = checker
        .slice(value)
        .strip_prefix("0.")
        .or_else(|| checker.slice(value).strip_prefix('.'));
    value.is_number_literal_expr()
        && digits.is_some_and(|s| {
            matches!(s.as_bytes().first(), Some(b'0'..=b'4'))
                && s.bytes().all(|b| b.is_ascii_digit())
        })
}

fn complement(checker: &Checker<'_>, value: &Expr) -> Option<Fix> {
    if small(checker, value) {
        return Some(Fix::unsafe_edit(Edit::insertion(
            "1 - ".into(),
            value.start(),
        )));
    }
    let list = value.as_list_expr()?;
    if !list.elts.iter().all(|e| small(checker, e)) {
        return None;
    }
    let mut edits = list
        .elts
        .iter()
        .map(|e| Edit::insertion("1 - ".into(), e.start()));
    Some(Fix::unsafe_edits(edits.next()?, edits))
}

fn conformal<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> bool {
    call.func
        .as_attribute_expr()
        .is_some_and(|a| a.attr.as_str() == "predict")
        || matches!(
            member(checker, &call.func),
            Some(
                "SplitConformalRegressor"
                    | "SplitConformalClassifier"
                    | "CrossConformalRegressor"
                    | "CrossConformalClassifier"
                    | "JackknifeAfterBootstrapRegressor"
                    | "ConformalizedQuantileRegressor"
                    | "CrossConformalizedQuantileRegressor"
                    | "ConditionalSplitConformalRegressor"
                    | "ConditionalSplitConformalClassifier"
            )
        )
}
