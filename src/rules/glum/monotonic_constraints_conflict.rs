use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Arguments, Expr, ExprCall, Keyword, Number};
use ruff_text_size::{Ranged, TextRange, TextSize};

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "glum/monotonic-constraints-conflict",
    name: "monotonic-constraints-conflict",
    pack: Pack::Glum,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Disallow combining `monotonic_constraints` with `A_ineq`/`b_ineq` or `l1_ratio > 0`.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(mc_kw) = call.arguments.find_keyword("monotonic_constraints") else {
        return;
    };
    if mc_kw.value.is_none_literal_expr() {
        return;
    }

    let has_non_none_ineq = call.arguments.keywords.iter().any(|kw| {
        matches!(kw.arg.as_deref(), Some("A_ineq" | "b_ineq")) && !kw.value.is_none_literal_expr()
    });
    if has_non_none_ineq {
        let fix = remove_ineq_keywords_fix(checker, &call.arguments);
        checker.report_full(
            &RULE,
            RULE.severity,
            call.range(),
            "monotonic_constraints cannot be combined with explicit A_ineq/b_ineq in glum and raises ValueError during fit. Use either monotonic_constraints or A_ineq/b_ineq.",
            fix,
        );
    }

    if let Some(l1_kw) = call.arguments.find_keyword("l1_ratio")
        && is_positive_number_literal(&l1_kw.value)
    {
        let fix = Fix::unsafe_edit(Edit::range_replacement(
            "0".to_string(),
            l1_kw.value.range(),
        ));
        checker.report_with_fix(
            &RULE,
            call.range(),
            "L1 penalties (l1_ratio > 0) are not supported with monotonic_constraints in glum and raise ValueError during fit. Set l1_ratio=0 or remove monotonic_constraints.",
            fix,
        );
    }
}

fn is_positive_number_literal(expr: &Expr) -> bool {
    let Expr::NumberLiteral(num) = expr else {
        return false;
    };
    match &num.value {
        Number::Int(int) => int.as_u64() != Some(0),
        Number::Float(val) => *val > 0.0 && val.is_finite(),
        Number::Complex { .. } => false,
    }
}

fn remove_ineq_keywords_fix(checker: &Checker<'_>, args: &Arguments) -> Option<Fix> {
    let ineq_kws: Vec<&Keyword> = args
        .keywords
        .iter()
        .filter(|kw| matches!(kw.arg.as_deref(), Some("A_ineq" | "b_ineq")))
        .collect();

    match ineq_kws.as_slice() {
        [only] => remove_keyword_argument(args, only, checker.tokens(), checker.source())
            .map(Fix::unsafe_edit),
        [first, second] => {
            let e1 = remove_keyword_argument(args, first, checker.tokens(), checker.source())?;
            let e2 = remove_keyword_argument(args, second, checker.tokens(), checker.source())?;
            if e1.end() <= e2.start() {
                return Some(Fix::unsafe_edits(e1, [e2]));
            }
            // `first` is arg 0 and `second` is arg 1 immediately after it, so their single-arg
            // edits share the comma between them. Merge into one deletion through `second`'s comma.
            let after_second = checker
                .tokens()
                .in_range(TextRange::new(second.end(), args.end()));
            let comma = after_second.iter().find_map(|tok| match tok.kind() {
                TokenKind::NonLogicalNewline | TokenKind::Newline => None,
                TokenKind::Comma => Some(*tok),
                _ => None,
            })?;
            // Reject if any non-newline token (e.g., a comment) precedes that comma.
            let has_intervening_token = after_second
                .iter()
                .take_while(|tok| tok.start() < comma.start())
                .any(|tok| {
                    !matches!(
                        tok.kind(),
                        TokenKind::NonLogicalNewline | TokenKind::Newline
                    )
                });
            if has_intervening_token {
                return None;
            }
            let tail = &checker.source()[usize::from(comma.end())..usize::from(args.end())];
            let horiz_ws = tail.len() - tail.trim_start_matches([' ', '\t']).len();
            let end = comma.end() + TextSize::try_from(horiz_ws).ok()?;
            Some(Fix::unsafe_edit(Edit::range_deletion(TextRange::new(
                first.start(),
                end,
            ))))
        }
        _ => None,
    }
}
