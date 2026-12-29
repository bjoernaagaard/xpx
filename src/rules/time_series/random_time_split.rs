use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::{frame, fresh_value, keyword_value, resolved, split};
use crate::edits::{ImportTarget, resolve_or_import};
use crate::rules::arch::set_keyword;
use crate::rules::pandas::lists_every_argument;
use ruff_diagnostics::{Edit, Fix};

pub static RULE: RuleMeta = RuleMeta {
    id: "time-series/random-time-split",
    name: "random-time-split",
    pack: Pack::TimeSeries,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use a chronological cutoff or TimeSeriesSplit for time-ordered rows.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if split(checker, call) {
        if keyword_value(call, "shuffle")
            .is_some_and(|v| !matches!(v,Expr::BooleanLiteral(b) if b.value))
            || call
                .arguments
                .args
                .first()
                .and_then(|input| frame(checker, input))
                .is_none()
        {
            return;
        }
        let fix = if keyword_value(call, "stratify").is_none() {
            set_keyword(checker, &call.arguments, "shuffle", "False").map(Fix::unsafe_edit)
        } else {
            None
        };
        checker.report_full(&RULE, RULE.severity, call.range(), RULE.summary, fix);
        return;
    }
    let Some(method) = call.func.as_attribute_expr() else {
        return;
    };
    match method.attr.as_str() {
        "sample"
            if !crate::rules::pandas::has_column_axis(&call.arguments)
                && frame(checker, &method.value).is_some()
                && (keyword_value(call, "frac").is_some_and(Expr::is_number_literal_expr)
                    || call
                        .arguments
                        .find_argument_value("n", 0)
                        .and_then(super::int_value)
                        .is_some_and(|n| n > 0)) =>
        {
            checker.report(&RULE, call.range(), RULE.summary);
        }
        "split" => {
            let Some(data) = call
                .arguments
                .find_argument_value("X", 0)
                .and_then(|x| frame(checker, x))
            else {
                return;
            };
            if let Some(ctor) = fresh_value(checker, &method.value).and_then(Expr::as_call_expr)
                && lists_every_argument(&ctor.arguments)
                && ["KFold", "ShuffleSplit"].iter().any(|name| {
                    resolved(checker, &ctor.func, &["sklearn", "model_selection", name])
                })
            {
                let fix = if method.value.is_call_expr() {
                    forward_split(checker, ctor, data.times.len())
                } else {
                    None
                };
                checker.report_full(&RULE, RULE.severity, ctor.range(), RULE.summary, fix);
            }
        }
        _ => {}
    }
}

fn forward_split(checker: &Checker<'_>, ctor: &ExprCall, rows: usize) -> Option<Fix> {
    if checker.indexer().comment_ranges().intersects(ctor.range())
        || ctor.arguments.args.len() > 1
        || !crate::rules::pandas::has_only_literals(&ctor.arguments)
    {
        return None;
    }
    let folds = match ctor.arguments.find_argument_value("n_splits", 0) {
        Some(value) => super::int_value(value).filter(|n| *n > 1)?,
        None => 5,
    };
    if rows <= usize::try_from(folds).ok()? {
        return None;
    }
    let (name, import) = resolve_or_import(
        checker,
        ImportTarget::Member {
            module: "sklearn.model_selection",
            member: "TimeSeriesSplit",
        },
        ctor.start(),
    )?;
    Some(Fix::unsafe_edits(
        Edit::range_replacement(format!("{name}(n_splits={folds})"), ctor.range()),
        import,
    ))
}
