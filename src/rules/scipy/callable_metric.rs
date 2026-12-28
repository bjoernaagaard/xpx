use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/callable-metric",
    name: "callable-metric",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass distance metrics to cdist and pdist by name.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, function: &str) {
    let position = match function {
        "cdist" => 2,
        "pdist" => 1,
        _ => return,
    };
    let Some(metric) = call.arguments.find_argument_value("metric", position) else {
        return;
    };
    let Some(name) = checker.semantic().resolve_qualified_name(metric) else {
        return;
    };
    let ["scipy", "spatial", "distance", name] = name.segments() else {
        return;
    };
    if !super::is_named_metric(name) || !checker.resolves_unambiguously_to_module(metric, "scipy") {
        return;
    }
    // Before Python 3.12, a string inside an f-string cannot reuse its quotes.
    let in_f_string = checker
        .semantic()
        .current_expressions()
        .any(Expr::is_f_string_expr);
    let fix = (!in_f_string && !super::has_comment(checker, metric)).then(|| {
        let quote = checker.stylist().quote();
        Fix::unsafe_edit(Edit::range_replacement(
            format!("{quote}{name}{quote}"),
            metric.range(),
        ))
    });
    checker.report_full(
        &RULE,
        RULE.severity,
        metric.range(),
        format!(
            "Passing {name} as a function makes {function} call it once per pair in Python. \
             Pass the name '{name}', which runs the same metric in C and ran 1,100 to 2,100 \
             times faster on 1,000,000 pairs."
        ),
        fix,
    );
}
