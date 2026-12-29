use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use super::{Frame, int_value, is_lag_method, keyword_value};

pub static RULE: RuleMeta = RuleMeta {
    id: "time-series/gap-unsafe-lag",
    name: "gap-unsafe-lag",
    pack: Pack::TimeSeries,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Regularize the calendar grid with asfreq, resample, or upsample first, or use calendar freq=, time-offset rolling, rolling_*_by, or ewm(times=...) so missing timestamps do not shift across gaps.",
};

pub(super) fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str, frame: &Frame<'_>) {
    if keyword_value(call, "freq").is_some() || keyword_value(call, "times").is_some() {
        return;
    }
    let args = &call.arguments;
    let rows = if is_lag_method(name) || name == "ewm" {
        args.args.len() <= 1
    } else {
        args.find_argument_value(
            if name == "rolling" {
                "window"
            } else {
                "window_size"
            },
            0,
        )
        .and_then(int_value)
        .is_some_and(|n| n > 0)
    };
    if rows
        && (checker.config().workflow.as_ref().is_some_and(|w| w.gaps) || gaps(frame) == Some(true))
    {
        checker.report(&RULE, call.range(), RULE.summary);
    }
}

fn gaps(frame: &Frame<'_>) -> Option<bool> {
    #[derive(PartialEq, Eq, Hash)]
    enum Series<'a> {
        Single,
        Name(&'a str),
        Number(i64),
    }
    let mut previous = rustc_hash::FxHashMap::default();
    let mut gap = false;
    let mut rows: Vec<_> = frame.times.iter().enumerate().collect();
    if frame.sorted.is_some() {
        rows.sort_unstable_by_key(|(_, time)| int_value(time));
    }
    for (index, time) in rows {
        let id = match frame.ids {
            Some(ids) => match ids.get(index)? {
                ruff_python_ast::Expr::StringLiteral(s) => Series::Name(s.value.to_str()),
                value => Series::Number(int_value(value)?),
            },
            None => Series::Single,
        };
        let now = int_value(time)?;
        if let Some(last) = previous.insert(id, now) {
            let delta = now.checked_sub(last)?;
            if delta <= 0 {
                return None;
            }
            gap |= delta > 1;
        }
    }
    Some(gap)
}
