use ruff_python_ast::{Expr, ExprCall, FStringPartRef, InterpolatedStringElement, StringFlags};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{append_argument, lists_every_argument};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/str-replace-regex-default",
    name: "str-replace-regex-default",
    pack: Pack::Pandas,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Pass `regex=True` to `str.replace` when the pattern is a regular expression.",
};

/// Check `df["phone"].str.replace(r"\D", "")`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let (Expr::Attribute(replace), Some(pattern)) =
        (call.func.as_ref(), call.arguments.args.first())
    else {
        return;
    };
    if !matches!(replace.value.as_ref(), Expr::Attribute(attr) if attr.attr.as_str() == "str")
        || call.arguments.find_argument("regex", 5).is_some()
        || !is_regular_expression(checker, pattern)
    {
        return;
    }
    let fix = lists_every_argument(&call.arguments)
        .then(|| append_argument(checker, &call.arguments, "regex=True"))
        .flatten();
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "str.replace reads the pattern as plain text since pandas 2.0, so this regular expression \
         matches nothing. Pass regex=True.",
        fix,
    );
}

/// Returns `true` for a text whose source has regular expression syntax that is unlikely in plain
/// text. `"."`, `"$"` and `"("` can be plain text.
fn is_regular_expression<'a>(checker: &Checker<'a>, pattern: &'a Expr) -> bool {
    let mut text = String::new();
    match pattern {
        Expr::StringLiteral(literal) => {
            for part in &literal.value {
                text.push_str(literal_content(checker.slice(part), part.flags));
            }
        }
        Expr::FString(fstring) => {
            for part in &fstring.value {
                match part {
                    FStringPartRef::Literal(part) => {
                        text.push_str(literal_content(checker.slice(part), part.flags));
                    }
                    FStringPartRef::FString(fpart) => {
                        for element in &fpart.elements {
                            match element {
                                InterpolatedStringElement::Literal(lit) => {
                                    text.push_str(checker.slice(lit));
                                }
                                InterpolatedStringElement::Interpolation(_) => {
                                    text.push_str("{}");
                                }
                            }
                        }
                    }
                }
            }
        }
        _ => return false,
    }
    let is_anchored = text.strip_prefix('^').is_some_and(|rest| !rest.is_empty());
    is_anchored || has_class_or_repeat(&text) || has_character_set(&text) || has_choice(&text)
}

/// Strip the exact string prefix and quote delimiters from one literal part.
fn literal_content(raw: &str, flags: impl StringFlags) -> &str {
    let quote_len = if flags.is_triple_quoted() { 3 } else { 1 };
    let after_prefix = raw.trim_start_matches(|character: char| character.is_ascii_alphabetic());
    after_prefix
        .get(quote_len..after_prefix.len().saturating_sub(quote_len))
        .unwrap_or("")
}

/// `\d`, `\W` or `\b`, or a `.`, set or group before `*` or `+`.
fn has_class_or_repeat(text: &str) -> bool {
    text.as_bytes().windows(2).any(|pair| {
        matches!(
            pair,
            [b'\\', b'd' | b'D' | b's' | b'S' | b'w' | b'W' | b'b' | b'B']
                | [b'.' | b']' | b')', b'*' | b'+']
        )
    })
}

/// `[abc]`, with at least one character inside.
fn has_character_set(text: &str) -> bool {
    let mut open = None;
    for (index, byte) in text.bytes().enumerate() {
        match byte {
            b'[' => {
                open = open.or(Some(index));
            }
            b']' => {
                if open.is_some_and(|start| index > start + 1) {
                    return true;
                }
                open = None;
            }
            _ => {}
        }
    }
    false
}

/// `a|b`, a pipe between two word characters.
fn has_choice(text: &str) -> bool {
    let is_word = |character: char| character.is_alphanumeric() || character == '_';
    text.match_indices('|').any(|(index, _)| {
        text[..index].ends_with(is_word) && text[index + 1..].starts_with(is_word)
    })
}
