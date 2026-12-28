use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::{argument_range, has_comment, imported_as, resolves_to};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/almost-equal-assert",
    name: "almost-equal-assert",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use assert_allclose with explicit tolerances.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let imported = resolves_to(checker, &call.func, "numpy")
        && checker
            .semantic()
            .matches_qualified_name(&call.func, &["numpy", "testing", name]);
    if !(imported
        || call.func.is_name_expr()
            && checker
                .semantic()
                .lookup_symbol(name)
                .binding_id()
                .is_none())
    {
        return;
    }
    let message = if name == "assert_approx_equal" {
        "Replace assert_approx_equal with assert_allclose and specify a relative tolerance, e.g. rtol=1e-6 for seven significant digits."
    } else {
        "Replace the legacy almost-equal assertion with assert_allclose using rtol=0 and atol=1.5 * 10**-decimal."
    };
    let fix = if imported && !has_comment(checker, call) {
        replacement(checker, call, name)
    } else {
        None
    };
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

fn replacement(checker: &Checker<'_>, call: &ExprCall, name: &str) -> Option<Fix> {
    let args = &call.arguments;
    let [a, b, ..] = args.args.as_ref() else {
        return None;
    };
    if a.is_starred_expr() || b.is_starred_expr() {
        return None;
    }
    let tolerance = match (name, args.len()) {
        ("assert_approx_equal", 2) => "rtol=1e-6".to_owned(),
        ("assert_approx_equal", _) => return None,
        ("assert_almost_equal", 2) => "rtol=0, atol=1.5e-7".to_owned(),
        (_, 2) => "rtol=0, atol=1.5e-6".to_owned(),
        (_, 3) => {
            let decimal = checker.slice(args.find_argument_value("decimal", 2)?);
            if !decimal.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            format!("rtol=0, atol=1.5e-{decimal}")
        }
        _ => return None,
    };
    let prefix = match call.func.as_ref() {
        Expr::Attribute(attr) => format!("{}.", checker.slice(&*attr.value)),
        _ if imported_as(
            checker,
            "assert_allclose",
            &["numpy", "testing", "assert_allclose"],
        ) =>
        {
            String::new()
        }
        _ => return None,
    };
    let text = format!(
        "{prefix}assert_allclose({}, {}, {tolerance})",
        checker.slice(argument_range(checker, a, args)),
        checker.slice(argument_range(checker, b, args))
    );
    Some(Fix::unsafe_edit(Edit::range_replacement(
        text,
        call.range(),
    )))
}
