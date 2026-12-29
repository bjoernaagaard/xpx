use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymc/deprecated-nuts-sampler-kwargs",
    name: "deprecated-nuts-sampler-kwargs",
    pack: Pack::Pymc,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Disallow deprecated `nuts_sampler_kwargs=` on `pm.sample`.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(kw) = call.arguments.find_keyword("nuts_sampler_kwargs") else {
        return;
    };

    if call.arguments.find_keyword("nuts").is_some() {
        let fix = remove_keyword_argument(&call.arguments, kw, checker.tokens(), checker.source())
            .map(Fix::unsafe_edit);
        checker.report_full(
            &RULE,
            Severity::Error,
            kw.range(),
            "Passing both nuts_sampler_kwargs= and nuts= to pm.sample raises ValueError in PyMC 6. Merge all NUTS options into nuts={...}.",
            fix,
        );
    } else {
        let value = checker.slice(&kw.value);
        // Rule `since` is PyMC 6.0, while passing external NUTS sampler backend options via `nuts=`
        // is gated at PyMC >= 6.4. Also require a dict literal (not `None`, which `nuts=None`
        // rejects via `.items()`/`.copy()`) and no `**kwargs` unpacking.
        let safe_value = matches!(kw.value, Expr::Dict(_))
            && !call.arguments.keywords.iter().any(|k| k.arg.is_none());
        let fix = kw.arg.as_ref().map(|arg| {
            let edit = Edit::range_replacement("nuts".to_string(), arg.range());
            if safe_value {
                Fix::safe_edit(edit)
            } else {
                Fix::unsafe_edit(edit)
            }
        });
        checker.report_full(
            RULE.since("6.0").replacement(&[6, 4]),
            Severity::Warning,
            kw.range(),
            format!(
                "nuts_sampler_kwargs= is deprecated in PyMC 6. Pass NUTS options via nuts={value} instead."
            ),
            fix,
        );
    }
}
