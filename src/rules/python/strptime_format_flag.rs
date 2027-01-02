use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::{Checker, expr_head_name};
use crate::edits::has_class_scope_name_collision;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{ambiguous_class_binding, in_raises_context};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/strptime-format-flag",
    name: "strptime-format-flag",
    pack: Pack::Python,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Do not use flag or width characters in strptime format directives.",
};

#[derive(Clone, Copy)]
struct FlaggedDirective<'a> {
    raw: &'a str,
    directive: &'a str,
    has_digit_flag: bool,
}

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if !call.arguments.keywords.is_empty() {
        return;
    }
    let [date_str, Expr::StringLiteral(fmt_lit)] = call.arguments.args.as_ref() else {
        return;
    };
    if date_str.is_starred_expr() {
        return;
    }
    let Some(flagged) = find_flagged_directive(fmt_lit.value.to_str()) else {
        return;
    };
    let sem = checker.semantic();
    if sem.in_annotation()
        || sem.in_type_alias_value()
        || sem.in_deferred_type_alias_value()
        || in_raises_context(checker)
        || !is_stdlib_strptime(checker, &call.func)
    {
        return;
    }
    checker.report(&RULE, fmt_lit.range(), format_message(flagged));
}

fn is_stdlib_strptime(checker: &Checker<'_>, func: &Expr) -> bool {
    let Some((head, scope)) = expr_head_name(func).zip(checker.eager_head_binding_scope(func))
    else {
        return false;
    };
    let sem = checker.semantic();
    let Some(qname) = sem.resolve_qualified_name(func) else {
        return false;
    };
    let root = match qname.segments() {
        ["datetime", "datetime" | "date" | "time", "strptime"] => "datetime",
        ["time", "strptime"] => "time",
        _ => return false,
    };
    let latest_in_scope = sem
        .lookup_symbol_in_scope(&head.id, sem.scope_id, false)
        .binding_id()
        .is_some_and(|latest| sem.binding(latest).scope == scope);
    if !latest_in_scope
        || has_class_scope_name_collision(sem, &head.id)
        || ambiguous_class_binding(checker, func)
        || checker.is_shadowed_by_active_type_param(&head.id, Some(scope))
    {
        return false;
    }
    let Some((owning_scope, earliest_import_end)) =
        checker.unconditional_module_import_end(func, root)
    else {
        return false;
    };
    owning_scope != sem.scope_id || earliest_import_end <= func.start()
}

fn find_flagged_directive(fmt: &str) -> Option<FlaggedDirective<'_>> {
    let bytes = fmt.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'%' {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'%' {
            i += 1;
            continue;
        }
        let (flags_end, has_caret, has_digit) = scan_flags_and_width(bytes, i);
        if flags_end == i {
            i = skip_unflagged_directive(bytes, i);
            continue;
        }
        i = flags_end;
        let Some(directive_end) = match_directive_end(bytes, i) else {
            continue;
        };
        let directive_start = i;
        i = directive_end;
        if has_caret {
            continue;
        }
        return Some(FlaggedDirective {
            raw: &fmt[start..directive_end],
            directive: &fmt[directive_start..directive_end],
            has_digit_flag: has_digit,
        });
    }
    None
}

fn scan_flags_and_width(bytes: &[u8], start: usize) -> (usize, bool, bool) {
    let mut i = start;
    let mut has_caret = false;
    let mut has_digit = false;
    while i < bytes.len() && matches!(bytes[i], b'-' | b'_' | b'0' | b'^' | b'#') {
        has_caret |= bytes[i] == b'^';
        has_digit |= bytes[i] == b'0';
        i += 1;
    }
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        has_digit = true;
        i += 1;
    }
    (i, has_caret, has_digit)
}

fn skip_unflagged_directive(bytes: &[u8], i: usize) -> usize {
    let two_byte = (bytes[i] == b':' && bytes.get(i + 1) == Some(&b'z'))
        || (bytes[i] == b'O' && bytes.get(i + 1).is_some_and(|&b| is_valid_o_directive(b)));
    i + if two_byte { 2 } else { 1 }
}

fn match_directive_end(bytes: &[u8], i: usize) -> Option<usize> {
    let &first = bytes.get(i)?;
    if first == b'O' && bytes.get(i + 1).is_some_and(|&b| is_valid_o_directive(b)) {
        Some(i + 2)
    } else if first.is_ascii_alphabetic() {
        Some(i + 1)
    } else {
        None
    }
}

fn is_portable_directive(directive: &str) -> bool {
    match directive.as_bytes() {
        [b'O', second] => is_valid_o_directive(*second),
        [byte] => matches!(
            byte,
            b'A' | b'B'
                | b'G'
                | b'H'
                | b'I'
                | b'M'
                | b'P'
                | b'R'
                | b'S'
                | b'T'
                | b'U'
                | b'V'
                | b'W'
                | b'X'
                | b'Y'
                | b'Z'
                | b'a'
                | b'b'
                | b'c'
                | b'd'
                | b'e'
                | b'f'
                | b'j'
                | b'k'
                | b'l'
                | b'm'
                | b'p'
                | b'r'
                | b'u'
                | b'w'
                | b'x'
                | b'y'
                | b'z'
        ),
        _ => false,
    }
}

fn is_valid_o_directive(byte: u8) -> bool {
    matches!(
        byte,
        b'C' | b'H' | b'I' | b'M' | b'S' | b'd' | b'e' | b'm' | b'p' | b'w' | b'y'
    )
}

fn accepts_unpadded_number(directive: &str) -> bool {
    matches!(
        directive,
        "d" | "e" | "m" | "H" | "I" | "k" | "l" | "M" | "S" | "j" | "U" | "V" | "W"
    )
}

fn format_message(flagged: FlaggedDirective<'_>) -> String {
    let FlaggedDirective {
        raw,
        directive,
        has_digit_flag,
    } = flagged;
    if accepts_unpadded_number(directive) {
        format!(
            "strptime does not support flag or width characters such as {raw}. Python 3.15 raises ValueError for them. Write %{directive}, which already reads a number without a leading zero."
        )
    } else if directive == "f" && has_digit_flag {
        format!(
            "strptime does not support flag or width characters such as {raw}. Python 3.15 raises ValueError for them. Write %f to read 1 to 6 fractional digits (verify width requirements if targeting Python 3.16+)."
        )
    } else if is_portable_directive(directive) {
        format!(
            "strptime does not support flag or width characters such as {raw}. Python 3.15 raises ValueError for them. Write %{directive} instead."
        )
    } else if directive == "F" {
        format!(
            "strptime does not support flag or width characters such as {raw}. Python 3.15 raises ValueError for them. Write %F on Python 3.15+, or %Y-%m-%d for compatibility with earlier Python versions."
        )
    } else if directive == "D" {
        format!(
            "strptime does not support flag or width characters such as {raw}. Python 3.15 raises ValueError for them. Write %D on Python 3.15+, or %m/%d/%y for compatibility with earlier Python versions."
        )
    } else if matches!(directive, "n" | "t") {
        format!(
            "strptime does not support flag or width characters such as {raw}. Python 3.15 raises ValueError for them. Write %{directive} on Python 3.15+ (unsupported as a strptime directive on Python 3.14 and earlier)."
        )
    } else {
        format!(
            "strptime does not support flag or width characters such as {raw}. Python 3.15 raises ValueError for them. Remove the flag or width characters and use a supported strptime directive."
        )
    }
}
