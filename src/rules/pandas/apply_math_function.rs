use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, ValueCallback, is_numpy_value_function, isolated_module_member, qualified_in,
    receiver_source, report_rewrite,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/apply-math-function",
    name: "apply-math-function",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Call a math function on the whole column instead of once per value.",
};

/// Functions of `math` that `NumPy` has under the same name.
const MATH_FUNCTIONS: &[&str] = &[
    "cbrt", "ceil", "cos", "cosh", "degrees", "exp", "expm1", "fabs", "floor", "isfinite", "isinf",
    "isnan", "log", "log10", "log1p", "log2", "radians", "sin", "sinh", "sqrt", "tan", "tanh",
    "trunc",
];

pub(super) fn check<'a>(checker: &mut Checker<'a>, site: &ValueCallback<'a>) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(function) = site.function() else {
        return;
    };
    if !site.runs_per_value() {
        return;
    }
    let column = receiver_source(checker, site.call);
    if checker.semantic().match_builtin_expr(function, "abs") {
        let text = format!("{column}.abs()");
        let message = format!("This calls abs once per value. Write {text} on the whole column.");
        let rewrite = (!site.is_index()).then(|| Rewrite::from(text));
        report_rewrite(checker, &RULE, site.call, message, rewrite);
    } else if is_numpy_value_function(checker, function) {
        // `Series.apply` already hands a NumPy function the whole column.
        if site.lambda.is_none() && !site.is_map {
            return;
        }
        let name = checker.slice(function);
        let text = format!("{name}({column})");
        let message =
            format!("This calls {name} once per value. Write {text} on the whole column.");
        report_rewrite(
            checker,
            &RULE,
            site.call,
            message,
            Some(Rewrite::from(text)),
        );
    } else if let Some(name) = qualified_in(checker, function, "math")
        && let ["math", name] = name.segments()
        && MATH_FUNCTIONS.contains(name)
    {
        let message = format!(
            "This calls math.{name} once per value. Write np.{name}({column}) on the whole column."
        );
        let rewrite =
            isolated_module_member(checker, "numpy", "np", name).map(|(function, import)| {
                Rewrite {
                    text: format!("{function}({column})"),
                    import,
                }
            });
        report_rewrite(checker, &RULE, site.call, message, rewrite);
    }
}
