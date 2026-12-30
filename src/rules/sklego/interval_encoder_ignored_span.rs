use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::parenthesized_range;
use ruff_python_ast::{ArgOrKeyword, Arguments, Expr, ExprCall, Number, UnaryOp};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::lists_every_argument;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/interval-encoder-ignored-span",
    name: "interval-encoder-ignored-span",
    pack: Pack::Sklego,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Check ignored and out-of-range IntervalEncoder spans.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    if !lists_every_argument(args) {
        return;
    }
    let Some(span) = args.find_argument("span", 1) else {
        return;
    };
    let (severity, message) = if invalid(span.value()) {
        (
            Severity::Error,
            "IntervalEncoder requires 0 < span <= 1 and raises ValueError at fit otherwise. Pass a span in (0, 1].",
        )
    } else if args
        .find_argument_value("method", 2)
        .and_then(Expr::as_string_literal_expr)
        .is_some_and(|s| matches!(s.value.to_str(), "increasing" | "decreasing"))
    {
        (
            Severity::Warning,
            "IntervalEncoder ignores span when method is \"increasing\" or \"decreasing\". Drop span or use method=\"normal\".",
        )
    } else {
        return;
    };
    let fix = remove_span(checker, args, span).map(Fix::unsafe_edit);
    let mut diagnostic = checker.diagnostic(&RULE, call.range(), message);
    diagnostic.severity = severity;
    diagnostic.fix = fix;
    diagnostic.evidence.push(Evidence::note(
        span.value().range(),
        "Explicit IntervalEncoder span",
    ));
    checker.emit(diagnostic);
}

fn invalid(span: &Expr) -> bool {
    let number = match span {
        Expr::NumberLiteral(n) => n,
        Expr::UnaryOp(op) if matches!(op.op, UnaryOp::USub | UnaryOp::UAdd) => {
            let Some(n) = op.operand.as_number_literal_expr() else {
                return false;
            };
            if op.op == UnaryOp::USub {
                return !matches!(n.value, Number::Complex { .. });
            }
            n
        }
        _ => return false,
    };
    match &number.value {
        Number::Int(i) => i.as_u64() != Some(1),
        Number::Float(f) => *f <= 0.0 || *f > 1.0,
        Number::Complex { .. } => false,
    }
}

fn remove_span(checker: &Checker<'_>, args: &Arguments, span: ArgOrKeyword<'_>) -> Option<Edit> {
    if let ArgOrKeyword::Keyword(kw) = span {
        return remove_keyword_argument(args, kw, checker.tokens(), checker.source());
    }
    let full = |expr: &Expr| {
        parenthesized_range(expr.into(), args.into(), checker.tokens()).unwrap_or(expr.range())
    };
    let edit = match args.args.as_slice() {
        [first, second] => {
            Edit::range_deletion(TextRange::new(full(first).end(), full(second).end()))
        }
        [_, second, third]
            if args.find_keyword("method").is_none()
                && third.is_named_expr()
                && full(third) == third.range() =>
        {
            Edit::range_replacement(
                format!("method={}", super::argument_text(checker, third)),
                TextRange::new(full(second).start(), third.end()),
            )
        }
        [_, second, third] if args.find_keyword("method").is_none() => Edit::range_replacement(
            "method=".into(),
            TextRange::new(full(second).start(), full(third).start()),
        ),
        _ => return None,
    };
    (!checker.indexer().comment_ranges().intersects(edit.range())).then_some(edit)
}
