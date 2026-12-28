use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{assigned_calls, has_unpacking, keyword, member, time_series};
use crate::rules::arch::append_keyword;
use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "mapie/shuffled-time-series-split",
    name: "shuffled-time-series-split",
    pack: Pack::Mapie,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Keep time-series train and test splits in chronological order.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if has_unpacking(call) || keyword(call, "shuffle").is_some() {
        return;
    }
    let semantic = checker.semantic();
    if member(checker, &call.func) != Some("train_conformalize_test_split")
        && !(checker.resolves_unambiguously_to_module(&call.func, "sklearn")
            && semantic.matches_qualified_name(
                &call.func,
                &["sklearn", "model_selection", "train_test_split"],
            ))
    {
        return;
    }
    let fitted = assigned_calls(checker, call, 0).any(|consumer| {
        let Some(method) = consumer.func.as_attribute_expr() else {
            return false;
        };
        if method.attr.as_str() != "fit" {
            return false;
        }
        let Some(Expr::Name(rows)) = consumer.arguments.args.first() else {
            return false;
        };
        let Some(binding) = semantic.resolve_name(rows) else {
            return false;
        };
        let Some(assignment) = semantic.current_statement().as_assign_stmt() else {
            return false;
        };
        let target = assignment
            .targets
            .first()
            .and_then(Expr::as_tuple_expr)
            .and_then(|tuple| tuple.elts.first());
        target.is_some_and(|x| x.range() == semantic.binding(binding).range())
            && time_series(checker, &method.value)
    });
    if !fitted {
        return;
    }
    let fix = if keyword(call, "stratify").is_some() {
        None
    } else {
        append_keyword(checker, &call.arguments, "shuffle=False").map(Fix::unsafe_edit)
    };
    checker.report_full(&RULE,RULE.severity,call.range(),
   "This split shuffles time-series rows. Pass shuffle=False to keep test rows after training rows.",fix);
}
