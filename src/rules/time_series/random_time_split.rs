use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use super::{frame, fresh_value, int_value, keyword_value, resolved, split, string};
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
    let args = &call.arguments;
    if split(checker, call) {
        if keyword_value(call, "shuffle")
            .is_some_and(|v| !matches!(v,Expr::BooleanLiteral(b) if b.value))
            || args
                .args
                .first()
                .and_then(|input| frame(checker, input))
                .is_none()
        {
            return;
        }
        let fix = if keyword_value(call, "stratify").is_none() {
            set_keyword(checker, args, "shuffle", "False").map(Fix::unsafe_edit)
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
            if args
                .find_argument_value("axis", 5)
                .is_none_or(|a| int_value(a) == Some(0) || string(a) == Some("index"))
                && frame(checker, &method.value).is_some()
                && (args
                    .find_argument_value("frac", 1)
                    .is_some_and(Expr::is_number_literal_expr)
                    || args
                        .find_argument_value("n", 0)
                        .and_then(int_value)
                        .is_some_and(|n| n > 0)) =>
        {
            checker.report(&RULE, call.range(), RULE.summary);
        }
        "split" => {
            let Some(data) = args
                .find_argument_value("X", 0)
                .and_then(|x| frame(checker, x))
            else {
                return;
            };
            if let Some(ctor) = fresh_value(checker, &method.value).and_then(Expr::as_call_expr)
                && lists_every_argument(&ctor.arguments)
                && let Some((_, folds)) =
                    [("KFold", 5), ("ShuffleSplit", 10)]
                        .into_iter()
                        .find(|(name, _)| {
                            resolved(checker, &ctor.func, &["sklearn", "model_selection", name])
                        })
            {
                let fix = if method.value.is_call_expr() {
                    forward_split(checker, ctor, data.times.len(), folds)
                } else {
                    None
                };
                checker.report_full(&RULE, RULE.severity, ctor.range(), RULE.summary, fix);
            }
        }
        _ => {}
    }
}

fn forward_split(checker: &Checker<'_>, ctor: &ExprCall, rows: usize, default: i64) -> Option<Fix> {
    if checker.indexer().comment_ranges().intersects(ctor.range())
        || ctor.arguments.args.len() > 1
        || !crate::rules::pandas::has_only_literals(&ctor.arguments)
    {
        return None;
    }
    let folds = match ctor.arguments.find_argument_value("n_splits", 0) {
        Some(value) => int_value(value).filter(|n| *n > 1)?,
        None => default,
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
