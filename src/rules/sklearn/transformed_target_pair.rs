use super::{member, remove};
use crate::checker::Checker;
use crate::edits::has_comment_or_continuation;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Keyword};
use ruff_text_size::Ranged;
use ruff_text_size::TextRange;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/transformed-target-pair",
    name: "transformed-target-pair",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Pair target functions or supply a transformer.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    let func = args.find_keyword("func");
    let inverse = args.find_keyword("inverse_func");
    let supplied = |kw: &Keyword| !kw.value.is_none_literal_expr();
    if !(func.is_some_and(supplied) || inverse.is_some_and(supplied))
        || member(checker, &call.func, "compose") != Some("TransformedTargetRegressor")
    {
        return;
    }
    let conflict = args.find_keyword("transformer").is_some_and(supplied);
    if conflict {
        let fix = drop_functions(checker, call, func, inverse);
        checker.report_full(&RULE,RULE.severity,call.range(),"TransformedTargetRegressor cannot use both a transformer and functions. Keep one of the two.",fix);
    }
    if has_keyword_unpacking(&call.arguments) {
        return;
    }
    match (func, inverse) {
        (Some(kw), None) => {
            let fix = if conflict {
                None
            } else {
                add_inverse(checker, kw)
            };
            checker.report_full(&RULE,RULE.severity,call.range(),"TransformedTargetRegressor requires inverse_func alongside func. For np.log1p, use np.expm1.",fix);
        }
        (None, Some(_)) => checker.report(
            &RULE,
            call.range(),
            "TransformedTargetRegressor requires func alongside inverse_func.",
        ),
        _ => {}
    }
}

fn add_inverse(checker: &Checker<'_>, kw: &Keyword) -> Option<Fix> {
    let Expr::Attribute(m) = &kw.value else {
        return None;
    };
    if !checker
        .semantic()
        .matches_qualified_name(&kw.value, &["numpy", "log1p"])
        || !checker.resolves_unambiguously_to_module(&kw.value, "numpy")
        || !m.value.is_name_expr()
    {
        return None;
    }
    Some(Fix::unsafe_edit(Edit::insertion(
        format!(", inverse_func={}.expm1", checker.slice(&*m.value)),
        kw.end(),
    )))
}

fn drop_functions(
    checker: &Checker<'_>,
    call: &ExprCall,
    func: Option<&Keyword>,
    inverse: Option<&Keyword>,
) -> Option<Fix> {
    let (Some(f), Some(i)) = (func, inverse) else {
        return remove(checker, call, func.or(inverse)?).map(Fix::unsafe_edit);
    };
    let a = remove(checker, call, f)?;
    let b = remove(checker, call, i)?;
    if a.end() <= b.start() || b.end() <= a.start() {
        return Some(Fix::unsafe_edits(a, [b]));
    }
    // When the two functions come first both deletions consume their shared comma.
    let [first, second, next, ..] = &*call.arguments.keywords else {
        return None;
    };
    if has_comment_or_continuation(checker, call.arguments.range())
        || !call.arguments.args.is_empty()
        || ![first, second]
            .iter()
            .all(|kw| matches!(kw.arg.as_deref(), Some("func" | "inverse_func")))
    {
        return None;
    }
    Some(Fix::unsafe_edit(Edit::range_deletion(TextRange::new(
        first.start(),
        next.start(),
    ))))
}
