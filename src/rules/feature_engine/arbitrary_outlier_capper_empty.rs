use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "feature_engine/arbitrary-outlier-capper-empty",
    name: "arbitrary-outlier-capper-empty",
    pack: Pack::FeatureEngine,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Require at least one non-empty capping dictionary on `ArbitraryOutlierCapper`.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    if call.arguments.args.iter().any(Expr::is_starred_expr)
        || call.arguments.keywords.iter().any(|kw| kw.arg.is_none())
    {
        return;
    }

    let has_positional = call
        .arguments
        .args
        .iter()
        .take(2)
        .any(|arg| !is_none_or_empty_dict(arg));
    let has_keyword = ["max_capping_dict", "min_capping_dict"]
        .into_iter()
        .filter_map(|name| call.arguments.find_keyword(name))
        .any(|kw| !is_none_or_empty_dict(&kw.value));

    if has_positional || has_keyword {
        return;
    }

    checker.report(
        &RULE,
        call.range(),
        "ArbitraryOutlierCapper requires at least one of max_capping_dict or min_capping_dict and raises ValueError when both are omitted or empty.",
    );
}

fn is_none_or_empty_dict(expr: &Expr) -> bool {
    expr.is_none_literal_expr() || matches!(expr, Expr::Dict(dict) if dict.items.is_empty())
}
