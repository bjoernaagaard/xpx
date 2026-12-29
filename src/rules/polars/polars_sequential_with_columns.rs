use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-sequential-with-columns",
    name: "polars-sequential-with-columns",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Combine independent with_columns expressions into a single call.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::edits::{expression_edit, has_trailing_comma, range_in_parent};
    use crate::rules::polars::{
        is_polars,
        typed::{FRAME, has_trivia, instances},
    };
    use ruff_diagnostics::Fix;
    use ruff_python_ast::{Arguments, Expr, ExprCall};
    use ruff_text_size::Ranged;

    pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, receiver: &'a Expr) {
        let Expr::Call(inner) = receiver else { return };
        let Expr::Attribute(attr) = &*inner.func else {
            return;
        };
        if attr.attr.as_str() != "with_columns" {
            return;
        }
        let Some(evidence) = instances(checker, &attr.value, FRAME) else {
            return;
        };
        let mut diagnostic = checker.diagnostic(
            &RULE,
            call.range(),
            "Combine independent with_columns expressions. Keep separate calls when later expressions need newly created columns.",
        );
        diagnostic.evidence = evidence;
        diagnostic.fix = combine(checker, inner, call);
        checker.emit(diagnostic);
    }

    fn combine<'a>(checker: &Checker<'a>, inner: &'a ExprCall, outer: &'a ExprCall) -> Option<Fix> {
        let first = &inner.arguments;
        let second = &outer.arguments;
        if checker.indexer().comment_ranges().intersects(outer.range())
            || [first, second].iter().any(|args| {
                !args.args.is_empty()
                    || args.keywords.is_empty()
                    || has_trivia(checker, args)
                    || crate::rules::arch::has_keyword_unpacking(args)
            })
            || !second.keywords.iter().all(|kw| {
                kw.arg
                    .as_deref()
                    .is_some_and(|name| first.find_keyword(name).is_none())
                    && independent(checker, first, &kw.value)
            })
        {
            return None;
        }
        let func = checker.slice(range_in_parent(checker, &inner.func, inner.into()));
        let left = checker.slice(first.inner_range());
        let right = checker.slice(second.inner_range());
        let separator = if has_trailing_comma(checker, first) {
            " "
        } else {
            ", "
        };
        Some(Fix::unsafe_edit(expression_edit(
            checker,
            outer.range(),
            format!("{func}({left}{separator}{right})"),
        )))
    }

    // Restrict merging to named outputs and known column reads. Wildcards,
    // selectors and opaque expressions may depend on the intermediate schema.
    fn independent<'a>(checker: &Checker<'a>, first: &Arguments, expr: &'a Expr) -> bool {
        let column = |name: &str| {
            name != "*" && !name.starts_with('^') && first.find_keyword(name).is_none()
        };
        let direct = |value: &Expr| {
            let Expr::Call(call) = value else {
                return false;
            };
            call.arguments.len() == 1
                && is_polars(checker, &call.func, "col")
                && matches!(&*call.arguments.args, [Expr::StringLiteral(name)] if column(name.value.to_str()))
        };
        match expr {
            Expr::NumberLiteral(_) | Expr::BooleanLiteral(_) | Expr::NoneLiteral(_) => true,
            Expr::StringLiteral(s) => column(s.value.to_str()),
            Expr::Name(_) => checker.all_assignments_match(expr, direct),
            Expr::BinOp(bin) => {
                // A computed string can name a different column than either literal.
                !bin.left.is_string_literal_expr()
                    && !bin.right.is_string_literal_expr()
                    && independent(checker, first, &bin.left)
                    && independent(checker, first, &bin.right)
            }
            _ => direct(expr),
        }
    }
}
