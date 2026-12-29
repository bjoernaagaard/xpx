use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/deprecated-argument",
    name: "deprecated-argument",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Replace deprecated arguments in SciPy calls.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, module: &str, member: &str) {
    let args = &call.arguments;
    let positional = if args.args.iter().any(Expr::is_starred_expr) {
        0
    } else {
        args.args.len()
    };
    let (key, message) = match (module, member) {
        ("signal", "lombscargle") => {
            if positional >= 4 {
                let message = if positional == 4 {
                    "The fourth positional argument of lombscargle is deprecated. Drop \
                 precenter and center y if it was True."
                } else {
                    "Drop the deprecated positional precenter argument of lombscargle, center \
                 y if it was True and pass normalize by keyword."
                };
                checker.report(RULE.since("1.17"), call.range(), message);
            }
            (
                "precenter",
                "lombscargle deprecated precenter=. Delete it and pass y - y.mean() as y \
                 where it was True.",
            )
        }
        ("linalg", "qr") => {
            if positional >= 3 {
                checker.report(
                    RULE.since("1.18"),
                    call.range(),
                    "qr no longer uses the third positional argument lwork. Delete it and \
                 pass mode and later arguments by keyword.",
                );
            }
            (
                "lwork",
                "qr no longer uses lwork=. Delete it before SciPy 1.20 removes it.",
            )
        }
        ("stats", "anderson_ksamp") => {
            if positional >= 2 {
                checker.report(
                    RULE.since("1.17"),
                    call.range(),
                    "The second positional argument of anderson_ksamp is deprecated. Pass \
                 variant='midrank' or variant='right' by keyword.",
                );
            }
            (
                "midrank",
                "anderson_ksamp replaced midrank= with variant=. Write variant='midrank' \
                 for True or variant='right' for False.",
            )
        }
        ("optimize", "linprog") => (
            "method",
            "linprog deprecated this method. Write method='highs' and update the \
                 solver options.",
        ),
        _ => return,
    };
    let Some(kw) = args.find_keyword(key) else {
        return;
    };
    if key == "method"
        && !["simplex", "interior-point", "revised simplex"]
            .iter()
            .any(|method| super::plain_string(&kw.value, method))
    {
        return;
    }
    let (message, fix) = if matches!(key, "precenter" | "lwork") {
        let edit = remove_keyword_argument(args, kw, checker.tokens(), checker.source());
        if key == "precenter" && matches!(&kw.value,Expr::BooleanLiteral(b) if !b.value) {
            (
                "lombscargle deprecated precenter=. Delete precenter=False, which is the \
                 default.",
                edit.map(Fix::safe_edit),
            )
        } else {
            (message, edit.map(Fix::unsafe_edit))
        }
    } else {
        (message, None)
    };
    checker.report_full(
        RULE.since(match key {
            "precenter" | "midrank" => "1.17",
            "lwork" => "1.18",
            _ => "1.9", // linprog's legacy methods
        }),
        RULE.severity,
        kw.range(),
        message,
        fix,
    );
}
