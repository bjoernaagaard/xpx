use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::{has_comment, numpy_attr};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/weighted-quantile-method",
    name: "weighted-quantile-method",
    pack: Pack::Numpy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass method=\"inverted_cdf\" when calling NumPy quantile/percentile with weights.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let Some(attr) = numpy_attr(checker, &call.func) else {
        return;
    };
    let args = &call.arguments;
    let Some(weights_kw) = args.find_keyword("weights") else {
        return;
    };
    let np = checker.slice(&*attr.value);

    if let Some(method_kw) = args.find_keyword("method") {
        if let Expr::StringLiteral(method_lit) = &method_kw.value
            && method_lit.value.to_str() != "inverted_cdf"
        {
            let m = checker.slice(&method_kw.value);
            let fix = (!has_comment(checker, method_kw)).then(|| {
                Fix::unsafe_edit(Edit::range_replacement(
                    "method=\"inverted_cdf\"".to_owned(),
                    method_kw.range(),
                ))
            });
            checker.report_full(
                &RULE,
                RULE.severity,
                method_kw.range(),
                format!(
                    "{np}.{name} with weights= raises ValueError for method={m}, because only method=\"inverted_cdf\" supports weights. Write method=\"inverted_cdf\", or drop weights= to keep the {m} estimate."
                ),
                fix,
            );
        }
        return;
    }

    if args.find_keyword("interpolation").is_some()
        || args.args.len() >= 6
        || args.args.iter().any(Expr::is_starred_expr)
        || args.keywords.iter().any(|kw| kw.arg.is_none())
    {
        return;
    }

    let fix = (!has_comment(checker, weights_kw)).then(|| {
        Fix::unsafe_edit(Edit::insertion(
            ", method=\"inverted_cdf\"".to_owned(),
            weights_kw.end(),
        ))
    });
    checker.report_full(
        &RULE,
        RULE.severity,
        weights_kw.range(),
        format!(
            "{np}.{name} with weights= and no method= raises ValueError, because the default method=\"linear\" does not support weights. Write method=\"inverted_cdf\"."
        ),
        fix,
    );
}
