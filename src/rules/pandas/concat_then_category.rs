use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{ArgOrKeyword, Expr, ExprCall};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{has_comment, is_pandas_function, range_in_parent, value_range};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/concat-then-category",
    name: "concat-then-category",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Join categorical parts with `union_categories=True` instead of a second cast.",
};

/// Check a call to `astype`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(astype) = call.func.as_ref() else {
        return;
    };
    let ([Expr::StringLiteral(dtype)], []) = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return;
    };
    let Expr::Call(concat) = astype.value.as_ref() else {
        return;
    };
    if dtype.value.to_str() != "category"
        || !is_pandas_function(checker, &concat.func, "concat")
        || concat.arguments.find_keyword("union_categories").is_some()
    {
        return;
    }
    let fix = union_categories(checker, concat, value_range(checker, astype), call);
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "concat(..., union_categories=True) keeps the categorical dtype without a second pass over \
         the data. This needs pandas 3.1 or later.",
        fix,
    );
}

fn union_categories(
    checker: &Checker<'_>,
    concat: &ExprCall,
    concat_range: TextRange,
    call: &ExprCall,
) -> Option<Fix> {
    let last = match concat.arguments.iter_source_order().last()? {
        // A generator without its own parentheses must be the only argument.
        ArgOrKeyword::Arg(Expr::Generator(generator)) if !generator.parenthesized => return None,
        ArgOrKeyword::Arg(argument) => {
            range_in_parent(checker, argument, (&concat.arguments).into())
        }
        ArgOrKeyword::Keyword(keyword) => keyword.range(),
    };
    let cast = TextRange::new(concat_range.end(), call.end());
    (!has_comment(checker, cast)).then(|| {
        Fix::unsafe_edits(
            Edit::insertion(", union_categories=True".to_string(), last.end()),
            [Edit::range_deletion(cast)],
        )
    })
}
