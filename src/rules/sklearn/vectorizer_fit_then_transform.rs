use super::{following, has_call, origin, same, single_arg};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, Stmt, token::parenthesized_range};
use ruff_text_size::Ranged;
use ruff_text_size::TextRange;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/vectorizer-fit-then-transform",
    name: "vectorizer-fit-then-transform",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Build the document matrix once with fit_transform.",
};

const MESSAGE: &str = "fit already builds the document matrix. Use fit_transform to avoid processing the same documents twice.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, method: &'a ExprAttribute) {
    let Some(docs) = single_arg(call) else { return };
    if docs.is_starred_expr() {
        return;
    }
    if method.attr.as_str() == "fit" {
        if matches!(checker.semantic().current_statement(),Stmt::Expr(e) if e.value.range()==call.range())
            && method.value.is_name_expr()
            && vectorizer(checker, &method.value)
            && has_call(following(checker), |later| {
                matches!(&*later.func,Expr::Attribute(m) if m.attr.as_str()=="transform" && same(&m.value,&method.value))
                    && single_arg(later).is_some_and(|x| same(docs, x))
            })
        {
            checker.report(&RULE, call.range(), MESSAGE);
        }
        return;
    }
    let Expr::Call(fit) = &*method.value else {
        return;
    };
    let Expr::Attribute(m) = &*fit.func else {
        return;
    };
    if m.attr.as_str() != "fit"
        || !single_arg(fit).is_some_and(|x| same(x, docs))
        || !vectorizer(checker, &m.value)
    {
        return;
    }
    let receiver = parenthesized_range((&*m.value).into(), m.into(), checker.tokens())
        .unwrap_or_else(|| m.value.range());
    let suffix = TextRange::new(receiver.end(), fit.end());
    let fix = (!checker.indexer().comment_ranges().intersects(suffix)).then(|| {
        Fix::unsafe_edits(
            Edit::range_deletion(suffix),
            [Edit::range_replacement(
                "fit_transform".into(),
                method.attr.range(),
            )],
        )
    });
    checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
}

fn vectorizer<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    origin(checker, expr, |value| {
        let Expr::Call(ctor) = value else {
            return false;
        };
        checker
            .semantic()
            .resolve_qualified_name(&ctor.func)
            .is_some_and(|name| {
                matches!(
                    name.segments(),
                    [
                        "sklearn",
                        "feature_extraction",
                        "text",
                        "CountVectorizer" | "TfidfVectorizer"
                    ]
                )
            })
            && checker.resolves_unambiguously_to_module(&ctor.func, "sklearn")
    })
}
