use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "effector/find-regions-feature-conflict",
    name: "find-regions-feature-conflict",
    pack: Pack::Effector,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Require exactly one of `feature=` or `features=` in `effector` `find_regions()`.",
};

const MESSAGE: &str = "effector find_regions() requires exactly one of feature= (single Partition) or features= (dict of Partitions) and raises ValueError when both or neither are passed.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let features_kw = call
        .arguments
        .find_keyword("features")
        .filter(|kw| !kw.value.is_none_literal_expr());
    let feature_kw = call
        .arguments
        .find_keyword("feature")
        .filter(|kw| !kw.value.is_none_literal_expr());
    let pos_feature = call
        .arguments
        .args
        .first()
        .filter(|arg| !arg.is_none_literal_expr() && !arg.is_starred_expr());

    if features_kw.is_some() && (feature_kw.is_some() || pos_feature.is_some()) {
        if let Some(fix) = build_conflict_fix(checker, call, feature_kw, pos_feature) {
            checker.report_with_fix(&RULE, call.range(), MESSAGE, fix);
        } else {
            checker.report(&RULE, call.range(), MESSAGE);
        }
        return;
    }

    let has_splat = call.arguments.args.iter().any(Expr::is_starred_expr)
        || call.arguments.keywords.iter().any(|kw| kw.arg.is_none());
    if !has_splat && features_kw.is_none() && feature_kw.is_none() && pos_feature.is_none() {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}

fn build_conflict_fix<'a>(
    checker: &Checker<'a>,
    call: &'a ExprCall,
    feature_kw: Option<&'a ruff_python_ast::Keyword>,
    pos_feature: Option<&'a Expr>,
) -> Option<Fix> {
    let mut edits = Vec::new();
    if let Some(arg) = pos_feature {
        edits.push(Edit::range_replacement("None".to_string(), arg.range()));
    }
    if let Some(kw) = feature_kw {
        let remove =
            remove_keyword_argument(&call.arguments, kw, checker.tokens(), checker.source())?;
        edits.push(remove);
    }
    let mut iter = edits.into_iter();
    let first = iter.next()?;
    Some(Fix::unsafe_edits(first, iter))
}
