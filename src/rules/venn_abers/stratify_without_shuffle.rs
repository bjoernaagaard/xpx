use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::append_keyword;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "venn_abers/stratify-without-shuffle",
    name: "stratify-without-shuffle",
    pack: Pack::VennAbers,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Require `shuffle=True` whenever `stratify=` is passed to Venn-Abers calibrators.",
};

const EXPLICIT_FALSE_MESSAGE: &str = "Passing stratify with shuffle=False raises ValueError (\"Stratified train/test split is not implemented for shuffle=False\") inside train_test_split. Set shuffle=True with a fixed random_state or omit stratify.";
const DEFAULT_FALSE_MESSAGE: &str = "VennAbersCV and VennAbersMultiClass default to shuffle=False, so passing stratify without shuffle=True raises ValueError inside train_test_split. Pass shuffle=True and an integer random_state, or omit stratify.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, class_name: &str) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(stratify_kw) = call.arguments.find_keyword("stratify") else {
        return;
    };
    if stratify_kw.value.is_none_literal_expr() {
        return;
    }

    let missing_random_state = call.arguments.find_keyword("random_state").is_none();

    if let Some(shuffle_kw) = call.arguments.find_keyword("shuffle") {
        if matches!(&shuffle_kw.value, Expr::BooleanLiteral(b) if !b.value) {
            let shuffle_edit =
                Edit::range_replacement("True".to_string(), shuffle_kw.value.range());
            let fix = if missing_random_state
                && let Some(rs_edit) = append_keyword(checker, &call.arguments, "random_state=0")
            {
                Fix::unsafe_edits(shuffle_edit, [rs_edit])
            } else {
                Fix::unsafe_edit(shuffle_edit)
            };
            checker.report_with_fix(&RULE, call.range(), EXPLICIT_FALSE_MESSAGE, fix);
        }
        return;
    }

    if matches!(class_name, "VennAbersMultiClass" | "VennAbersCV")
        && !has_keyword_unpacking(&call.arguments)
    {
        let kw_str = if missing_random_state {
            "shuffle=True, random_state=0"
        } else {
            "shuffle=True"
        };
        if let Some(edit) = append_keyword(checker, &call.arguments, kw_str) {
            checker.report_with_fix(
                &RULE,
                call.range(),
                DEFAULT_FALSE_MESSAGE,
                Fix::unsafe_edit(edit),
            );
        } else {
            checker.report(&RULE, call.range(), DEFAULT_FALSE_MESSAGE);
        }
    }
}
