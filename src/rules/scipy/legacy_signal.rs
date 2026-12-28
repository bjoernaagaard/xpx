use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::Edit;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/legacy-signal",
    name: "legacy-signal",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace legacy signal functions with ShortTimeFFT methods or freqz_sos.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, member: &str) {
    match member {
        "stft" | "istft" | "spectrogram" | "check_COLA" => checker.report(
            &RULE, call.range(),
            format!("SciPy marks signal.{member} as legacy. Use the corresponding method of ShortTimeFFT."),
        ),
        "sosfreqz" => {
            let Expr::Attribute(attr) = &*call.func else { return };
            let fix = checker.version_gated_edit(
                "scipy",
                &[1, 15],
                Edit::range_replacement("freqz_sos".into(), attr.attr.range()),
            );
            checker.report_with_fix(
                &RULE,
                attr.range(),
                "Use signal.freqz_sos in place of its legacy alias signal.sosfreqz on SciPy 1.15 or later.",
                fix,
            );
        }
        _ => {}
    }
}
