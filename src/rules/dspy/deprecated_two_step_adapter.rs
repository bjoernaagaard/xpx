use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Arguments, Expr, ExprCall};
use ruff_text_size::{Ranged, TextRange, TextSize};

use crate::checker::Checker;
use crate::edits::{ensure_import, remove_keyword_argument};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::dspy::can_use_dspy_module;

pub static RULE: RuleMeta = RuleMeta {
    id: "dspy/deprecated-two-step-adapter",
    name: "deprecated-two-step-adapter",
    pack: Pack::Dspy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace deprecated `dspy.TwoStepAdapter` with `dspy.JSONAdapter` or `dspy.XMLAdapter`.",
};

const MESSAGE: &str = "dspy.TwoStepAdapter is deprecated in DSPy 3.5 and will be removed in 3.6. Use dspy.JSONAdapter() for structured outputs or dspy.XMLAdapter() otherwise.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let has_splat = call.arguments.args.iter().any(Expr::is_starred_expr)
        || call.arguments.keywords.iter().any(|kw| kw.arg.is_none());
    if has_splat {
        checker.report(&RULE, call.range(), MESSAGE);
        return;
    }

    if let Some(fix) = build_fix(checker, call) {
        checker.report_with_fix(&RULE, call.range(), MESSAGE, fix);
    } else {
        checker.report(&RULE, call.range(), MESSAGE);
    }
}

fn build_fix(checker: &Checker<'_>, call: &ExprCall) -> Option<Fix> {
    if !can_use_dspy_module(checker) {
        return None;
    }
    let has_pos = !call.arguments.args.is_empty();
    let kw_extraction = call.arguments.find_keyword("extraction_model");
    if has_pos && kw_extraction.is_some() {
        return None;
    }

    let rename = Edit::range_replacement("dspy.JSONAdapter".to_string(), call.func.range());
    let mut extra_edits = Vec::new();
    if has_pos {
        extra_edits.push(remove_first_positional_argument(checker, &call.arguments)?);
    } else if let Some(kw) = kw_extraction {
        extra_edits.push(remove_keyword_argument(
            &call.arguments,
            kw,
            checker.tokens(),
            checker.source(),
        )?);
    }
    if let Some(imp) = ensure_import(checker, "dspy", None) {
        extra_edits.push(imp);
    }

    Some(Fix::unsafe_edits(rename, extra_edits))
}

fn remove_first_positional_argument(checker: &Checker<'_>, arguments: &Arguments) -> Option<Edit> {
    let arg = arguments.args.first()?;
    let arg_range = arg.range();
    let args_range = arguments.range();
    let tokens = checker.tokens();

    if tokens
        .in_range(arg_range)
        .iter()
        .any(|t| t.kind() == TokenKind::Comment)
    {
        return None;
    }

    let before = tokens.in_range(TextRange::new(args_range.start(), arg_range.start()));
    if before.first().is_none_or(|t| t.kind() != TokenKind::Lpar) {
        return None;
    }
    if before[1..]
        .iter()
        .any(|t| !matches!(t.kind(), TokenKind::NonLogicalNewline | TokenKind::Newline))
    {
        return None;
    }

    let after = tokens.in_range(TextRange::new(arg_range.end(), args_range.end()));
    let next = after
        .iter()
        .find(|t| !matches!(t.kind(), TokenKind::NonLogicalNewline | TokenKind::Newline))?;
    match next.kind() {
        TokenKind::Comma => {
            let mut end = next.end();
            let tail = &checker.source()[usize::from(end)..usize::from(args_range.end())];
            let horiz_ws = tail.len() - tail.trim_start_matches([' ', '\t']).len();
            end += TextSize::try_from(horiz_ws).ok()?;
            Some(Edit::range_deletion(TextRange::new(arg_range.start(), end)))
        }
        TokenKind::Rpar if arguments.len() == 1 => Some(Edit::range_deletion(arg_range)),
        _ => None,
    }
}
