use ruff_diagnostics::{Applicability, Fix};
use ruff_python_ast::helpers::is_const_true;
use ruff_python_ast::{Expr, ExprAttribute, ExprCall};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    lists_every_argument, method_call, method_suffix_range, numpy_member, receiver_source,
    reduction_in_lambda, replacement,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/rolling-apply",
    name: "rolling-apply",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Call the method of a rolling window instead of a Python function per window.",
};

/// Check `rolling(20).apply(f)`, `rolling(20).agg(np.max)` and the same calls after `expanding()`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(method) = call.func.as_ref() else {
        return;
    };
    let Some((window, _)) = method_call(&method.value) else {
        return;
    };
    let window = window.attr.as_str();
    if !matches!(window, "rolling" | "expanding") {
        return;
    }
    let is_apply = method.attr.as_str() == "apply";
    if window == "rolling"
        && let Some(function) = numpy_function(checker, call, is_apply)
    {
        check_numpy_function(checker, call, method, function);
    } else if is_apply {
        check_apply(checker, call, method);
    }
}

/// `max` in `agg(np.max)` and in `apply(np.max, raw=True)`.
fn numpy_function<'a>(
    checker: &Checker<'a>,
    call: &'a ExprCall,
    is_apply: bool,
) -> Option<&'a str> {
    let [function] = call.arguments.args.as_ref() else {
        return None;
    };
    let has_wanted_options = match call.arguments.keywords.as_ref() {
        [] => !is_apply,
        [raw] => is_apply && raw.arg.as_deref() == Some("raw") && is_const_true(&raw.value),
        _ => false,
    };
    has_wanted_options
        .then(|| numpy_member(checker, function))
        .flatten()
}

fn check_numpy_function<'a>(
    checker: &mut Checker<'a>,
    call: &'a ExprCall,
    method: &'a ExprAttribute,
    function: &str,
) {
    let start = "A NumPy function passed to a rolling window runs once per window.";
    match function {
        "sum" | "mean" | "min" | "max" | "median" => {
            let message = format!(
                "{start} Write {}.{function}().",
                receiver_source(checker, call)
            );
            let fix = window_method(checker, call, method, function);
            checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
        }
        // NumPy divides by n, and the methods of a window divide by n - 1.
        "std" | "var" => checker.report(
            &RULE,
            call.range(),
            format!("{start} Call the window method, such as .max()."),
        ),
        _ => {}
    }
}

fn check_apply<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, method: &'a ExprAttribute) {
    let arguments = &call.arguments;
    let lambda_method = match (arguments.args.as_ref(), arguments.keywords.as_ref()) {
        ([function], []) => reduction_in_lambda(function),
        _ => None,
    };
    if let Some(name) = lambda_method {
        let applicability = match name {
            "min" | "max" | "median" => Applicability::Safe,
            // The window methods keep running totals, which can round in another way.
            "sum" | "mean" | "std" | "var" => Applicability::Unsafe,
            _ => return,
        };
        let message = format!(
            "Call {}.{name}() directly. rolling.apply runs a Python function once per window.",
            receiver_source(checker, call)
        );
        let fix = window_method(checker, call, method, name)
            .map(|fix| fix.with_applicability(applicability));
        checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
    } else if !arguments.is_empty()
        && lists_every_argument(arguments)
        && arguments.find_argument_value("raw", 1).is_none()
        && arguments.find_argument_value("engine", 2).is_none()
    {
        checker.report(
            &RULE,
            call.range(),
            "Without raw=True, rolling.apply builds a Series for every window. Pass raw=True if \
             the function works on a numpy array, or engine=\"numba\" if numba is installed, which \
             was 9 times faster again after a compile of about one second.",
        );
    }
}

/// `apply(lambda w: w.max())` -> `max()`.
fn window_method(
    checker: &Checker<'_>,
    call: &ExprCall,
    method: &ExprAttribute,
    name: &str,
) -> Option<Fix> {
    method_suffix_range(checker, call)?;
    replacement(
        checker,
        TextRange::new(method.attr.start(), call.end()),
        format!("{name}()"),
    )
}
