use super::{cv_function, import_member, member, origin, search};
use crate::checker::Checker;
use crate::edits::append_keyword;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{has_keyword_unpacking, lists_every_argument};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/groups-ignored",
    name: "groups-ignored",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use a group-aware splitter when passing groups.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let groups = call
        .arguments
        .find_keyword("groups")
        .filter(|g| !g.value.is_none_literal_expr());
    let edit = if groups.is_some() && cv_function(checker, call) {
        let cv = call.arguments.find_keyword("cv");
        match cv.map(|k| &k.value) {
            None if !has_keyword_unpacking(&call.arguments) => {
                append_keyword(checker, &call.arguments, "cv=GroupKFold()")
            }
            Some(n) if integer(n) && !has_keyword_unpacking(&call.arguments) => {
                Some(Edit::range_replacement(
                    format!("GroupKFold(n_splits={})", checker.slice(n)),
                    n.range(),
                ))
            }
            Some(Expr::Call(c)) if member(checker, &c.func, "model_selection") == Some("KFold") => {
                (c.arguments.args.len() <= 1
                    && lists_every_argument(&c.arguments)
                    && c.arguments
                        .keywords
                        .iter()
                        .all(|k| k.arg.as_deref() == Some("n_splits")))
                .then(|| Edit::range_replacement("GroupKFold".into(), c.func.range()))
            }
            Some(v)
                if origin(checker, v, |e| {
                    plain(checker, e)
                        || matches!(e,Expr::Call(c) if member(checker,&c.func,"model_selection")==Some("PredefinedSplit"))
                }) =>
            {
                None
            }
            _ => return,
        }
    } else if let Expr::Attribute(m) = &*call.func {
        match m.attr.as_str() {
            "split"
                if (groups.is_some()
                    || call
                        .arguments
                        .find_positional(2)
                        .is_some_and(|g| !g.is_none_literal_expr()))
                    && origin(checker, &m.value, |e| plain(checker, e)) =>
            {
                None
            }
            "fit"
                if groups.is_some() && origin(checker, &m.value, |e| plain_search(checker, e)) =>
            {
                m.value
                    .as_call_expr()
                    .filter(|c| c.arguments.find_keyword("cv").is_none())
                    .and_then(|c| {
                        append_keyword(checker, &c.arguments, "cv=GroupKFold(n_splits=5)")
                    })
            }
            _ => return,
        }
    } else {
        return;
    };
    let fix = edit.and_then(|e| {
        Some(Fix::unsafe_edits(
            e,
            import_member(
                checker,
                "sklearn.model_selection",
                "GroupKFold",
                call.start(),
            )?,
        ))
    });
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "This splitter ignores groups, so rows from one group can appear in both training and test folds. Use GroupKFold or GroupShuffleSplit.",
        fix,
    );
}

fn integer(expr: &Expr) -> bool {
    matches!(expr,Expr::NumberLiteral(n) if matches!(n.value,Number::Int(_)))
}

fn plain(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::Call(call) = expr else { return false };
    matches!(
        member(checker, &call.func, "model_selection"),
        Some(
            "KFold"
                | "StratifiedKFold"
                | "ShuffleSplit"
                | "StratifiedShuffleSplit"
                | "RepeatedKFold"
                | "RepeatedStratifiedKFold"
                | "TimeSeriesSplit"
                | "LeaveOneOut"
                | "LeavePOut"
        )
    )
}

fn plain_search(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::Call(call) = expr else { return false };
    search(checker, call)
        && !has_keyword_unpacking(&call.arguments)
        && call
            .arguments
            .find_keyword("cv")
            .is_none_or(|k| integer(&k.value) || plain(checker, &k.value))
}
