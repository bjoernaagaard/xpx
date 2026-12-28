use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{expected_to_raise, has_unpacking, keyword, string_keyword};
use crate::edits::remove_keyword_argument;
use crate::rules::arch::set_keyword;
use ruff_diagnostics::Fix;
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "mapie/risk-control-method",
    name: "risk-control-method",
    pack: Pack::Mapie,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Choose a control method compatible with the risk.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if expected_to_raise(checker) {
        return;
    }
    let precision = string_keyword(call, "risk") == Some("precision");
    let method = string_keyword(call, "method");
    let missing = keyword(call, "confidence_level").is_none() && !has_unpacking(call);
    let mismatch = if precision && matches!(method, Some("crc" | "rcps")) {
        Some((
            r#""ltt""#,
            "Precision requires method='ltt' with a confidence level.",
        ))
    } else if method == Some("ltt")
        && !has_unpacking(call)
        && (keyword(call, "risk").is_none() || string_keyword(call, "risk") == Some("recall"))
    {
        Some((
            r#""rcps""#,
            "Recall requires method='crc' or 'rcps'. Use rcps for a confidence guarantee.",
        ))
    } else {
        None
    };
    if let Some((replacement, message)) = mismatch {
        let fix = set_keyword(checker, &call.arguments, "method", replacement).map(|rename| {
            let level = missing
                .then(|| set_keyword(checker, &call.arguments, "confidence_level", "0.9"))
                .flatten();
            Fix::unsafe_edits(rename, level)
        });
        checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
    }
    if missing && (method == Some("rcps") || (precision && method != Some("crc"))) {
        let fix =
            set_keyword(checker, &call.arguments, "confidence_level", "0.9").map(Fix::unsafe_edit);
        checker.report_full(
            &RULE,
            RULE.severity,
            call.range(),
            "This risk control method requires confidence_level. Pass a level such as 0.9.",
            fix,
        );
    }
    if method == Some("crc") {
        for name in ["confidence_level", "rcps_bound"] {
            if let Some(kw) = call.arguments.find_keyword(name)
                && !kw.value.is_none_literal_expr()
            {
                let fix = remove_keyword_argument(
                    &call.arguments,
                    kw,
                    checker.tokens(),
                    checker.source(),
                )
                .map(Fix::unsafe_edit);
                checker.report_full(&RULE,Severity::Warning,kw.range(),format!("The crc method ignores {name}. Drop it or use rcps for a confidence guarantee."),fix);
            }
        }
    }
}
