use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::Stmt;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/legacy-fftpack",
    name: "legacy-fftpack",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Import compatible FFT functions from scipy.fft.",
};

pub fn check(checker: &mut Checker<'_>, stmt: &Stmt) {
    let fix = match stmt {
        Stmt::Import(import) if import.names.iter().any(|alias| fftpack(&alias.name)) => None,
        Stmt::ImportFrom(import) if import.level == 0 => {
            let Some(module) = &import.module else {
                return;
            };
            match module.as_str() {
                "scipy"
                    if import
                        .names
                        .iter()
                        .any(|alias| alias.name.as_str() == "fftpack") =>
                {
                    None
                }
                "scipy.fftpack"
                    if import.names.iter().all(|alias| compatible(&alias.name))
                        && !super::has_comment(checker, module) =>
                {
                    Some(Fix::unsafe_edit(Edit::range_replacement(
                        "scipy.fft".into(),
                        module.range(),
                    )))
                }
                name if fftpack(name) => None,
                _ => return,
            }
        }
        _ => return,
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        stmt.range(),
        "scipy.fftpack is legacy. Use scipy.fft and check the output layout of \
                 real FFTs such as rfft.",
        fix,
    );
}

fn fftpack(name: &str) -> bool {
    name == "scipy.fftpack" || name.starts_with("scipy.fftpack.")
}

fn compatible(name: &str) -> bool {
    matches!(
        name,
        "fft"
            | "ifft"
            | "fft2"
            | "ifft2"
            | "fftn"
            | "ifftn"
            | "dct"
            | "idct"
            | "dst"
            | "idst"
            | "dctn"
            | "idctn"
            | "dstn"
            | "idstn"
            | "fftshift"
            | "ifftshift"
            | "fftfreq"
            | "next_fast_len"
    )
}
