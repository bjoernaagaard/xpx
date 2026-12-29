use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    ArgOrKeyword, Arguments, Expr, ExprCall, ExprDict, Number, token::parenthesized_range,
};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "lightgbm/boost-round-overridden",
    name: "boost-round-overridden",
    pack: Pack::Lightgbm,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Report explicit boosting rounds overridden by LightGBM parameters.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    // Dropping a duplicate argument would turn an invalid call into a valid one.
    if (args.find_keyword("params").is_some() && args.find_positional(0).is_some())
        || (args.find_keyword("num_boost_round").is_some() && args.find_positional(2).is_some())
    {
        return;
    }
    let Some(params) = super::params(call) else {
        return;
    };
    let Some(limit) = args.find_argument("num_boost_round", 2) else {
        return;
    };
    let Some(rounds) = effective_rounds(params) else {
        return;
    };
    let Some(count) = positive_int(limit.value()) else {
        return;
    };
    if count == rounds {
        return;
    }
    let edit = remove_limit(checker, args, limit);
    let advice = if edit.is_some() {
        "Keep the effective round count in params."
    } else {
        "Remove the ignored argument by hand, passing any later positional arguments by keyword."
    };
    let message = format!(
        "LightGBM uses {rounds} from params instead of the num_boost_round argument {count}. {advice}"
    );
    checker.report_fact(
        &RULE,
        limit.range(),
        message,
        edit.map(Fix::safe_edit),
        Evidence::note(
            params.range(),
            "These parameters specify a different round count",
        ),
    );
}

fn positive_int(value: &Expr) -> Option<u64> {
    let Number::Int(i) = &value.as_number_literal_expr()?.value else {
        return None;
    };
    i.as_u64().filter(|n| *n > 0)
}

// num_iterations takes priority. With multiple aliases alone, the winner is ambiguous.
fn effective_rounds(params: &ExprDict) -> Option<u64> {
    let mut primary = None;
    let mut alias = None;
    let mut ambiguous = false;
    for item in &params.items {
        let key = item.key.as_ref()?.as_string_literal_expr()?.value.to_str();
        match key {
            "num_iterations" => {
                if primary.replace(&item.value).is_some() {
                    return None;
                }
            }
            "num_iteration" | "n_iter" | "num_tree" | "num_trees" | "num_round" | "num_rounds"
            | "nrounds" | "num_boost_round" | "n_estimators" | "max_iter" => {
                ambiguous |= alias.replace(&item.value).is_some();
            }
            _ => {}
        }
    }
    if let Some(value) = primary {
        positive_int(value)
    } else if ambiguous {
        None
    } else {
        positive_int(alias?)
    }
}

fn remove_limit(checker: &Checker<'_>, args: &Arguments, limit: ArgOrKeyword<'_>) -> Option<Edit> {
    if let ArgOrKeyword::Keyword(kw) = limit {
        return remove_keyword_argument(args, kw, checker.tokens(), checker.source());
    }
    let [_, data, rounds] = args.args.as_slice() else {
        return None;
    };
    let end = |e: &Expr| {
        parenthesized_range(e.into(), args.into(), checker.tokens())
            .unwrap_or(e.range())
            .end()
    };
    let range = TextRange::new(end(data), end(rounds));
    (!checker.indexer().comment_ranges().intersects(range)).then(|| Edit::range_deletion(range))
}
