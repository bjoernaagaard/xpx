use super::{cv_function, group_splitter, member, origin, search};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/missing-groups",
    name: "missing-groups",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Supply groups when using a group-aware splitter.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let args = &call.arguments;
    if args.find_keyword("groups").is_some() || has_keyword_unpacking(&call.arguments) {
        return;
    }
    let missing = if let Some(cv) = args.find_keyword("cv") {
        args.find_keyword("params").is_none()
            && cv_function(checker, call)
            && origin(checker, &cv.value, |e| group_splitter(checker, e))
    } else if let Expr::Attribute(m) = &*call.func
        && (1..=2).contains(&args.len())
        && !args.args.iter().any(Expr::is_starred_expr)
    {
        match m.attr.as_str() {
            "split" => origin(checker, &m.value, |e| group_splitter(checker, e)),
            "fit" => checker.all_assignments_match(&m.value, |e| {
                let Expr::Call(ctor) = e else { return false };
                (search(checker, ctor)
                    || member(checker, &ctor.func, "feature_selection") == Some("RFECV"))
                    && ctor
                        .arguments
                        .find_keyword("cv")
                        .is_some_and(|cv| group_splitter(checker, &cv.value))
            }),
            _ => false,
        }
    } else {
        false
    };
    if missing {
        checker.report(
            &RULE,
            call.range(),
            "This splitter needs a group for every row. Pass groups to avoid a ValueError.",
        );
    }
}
