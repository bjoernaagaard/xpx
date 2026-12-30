use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::set_keyword_value;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;
use crate::rules::venn_abers::has_non_none_estimator;

pub static RULE: RuleMeta = RuleMeta {
    id: "venn_abers/inductive-missing-cal-size",
    name: "inductive-missing-cal-size",
    pack: Pack::VennAbers,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Require `cal_size` or `train_proper_size` for Inductive Venn-Abers with an estimator.",
};

const MESSAGE: &str = "Inductive Venn-Abers (inductive=True) requires cal_size or train_proper_size when wrapping an unfitted estimator and raises Exception at fit time if both are None. Pass cal_size (for example cal_size=0.2) or train_proper_size.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE)
        || has_keyword_unpacking(&call.arguments)
        || !has_non_none_estimator(&call.arguments)
    {
        return;
    }

    if call
        .arguments
        .find_keyword("inductive")
        .is_some_and(|kw| matches!(&kw.value, Expr::BooleanLiteral(b) if !b.value))
    {
        return;
    }

    if call.arguments.find_keyword("cv").is_some() {
        return;
    }

    if ["cal_size", "train_proper_size"].into_iter().any(|name| {
        call.arguments
            .find_keyword(name)
            .is_some_and(|kw| !kw.value.is_none_literal_expr())
    }) {
        return;
    }

    if let Some(edit) = set_keyword_value(checker, &call.arguments, "cal_size", "0.2") {
        checker.report_with_fix(&RULE, call.range(), MESSAGE, Fix::unsafe_edit(edit));
    } else {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}
