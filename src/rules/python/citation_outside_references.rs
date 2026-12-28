use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, Stmt, StringFlags, StringLiteral, whitespace::indentation};
use ruff_python_semantic::ScopeKind;
use ruff_text_size::{Ranged, TextLen, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/citation-outside-references",
    name: "citation-outside-references",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Move author citations into docstring References sections.",
};

pub fn check(checker: &mut Checker<'_>) {
    if !checker.is_rule_enabled(&RULE) || !checker.config().matches_citation_path(checker.path()) {
        return;
    }
    let source = checker.source();
    // Avoid visiting tokens for comments in files with no potential citations.
    if source.contains('#')
        && (source.contains("et al.")
            || source.contains("19")
            || source.contains("20")
            || source.contains("18"))
    {
        for token in checker.tokens().iter().filter(|t| t.kind().is_comment()) {
            scan(checker, token.range(), None);
        }
    }
    docstring(checker, checker.module_body());
    for idx in checker.semantic().scopes.indices() {
        let body = match checker.semantic().scopes[idx].kind {
            ScopeKind::Class(c) => &c.body,
            ScopeKind::Function(f) => &f.body,
            _ => continue,
        };
        docstring(checker, body);
    }
}

fn docstring(checker: &mut Checker<'_>, body: &[Stmt]) {
    let Some(Stmt::Expr(stmt)) = body.first() else {
        return;
    };
    let Expr::StringLiteral(doc) = stmt.value.as_ref() else {
        return;
    };
    for part in doc.value.as_slice() {
        let text = checker.slice(part.content_range());
        let mut lines = text.split_inclusive('\n').peekable();
        let mut start = part.content_range().start();
        while let Some(line) = lines.next() {
            if line.trim() == "References"
                && lines.peek().is_some_and(|s| {
                    let s = s.trim();
                    s.len() >= 3 && s.bytes().all(|b| b == b'-')
                })
            {
                return;
            }
            scan(
                checker,
                TextRange::at(start, line.text_len()),
                (!doc.value.is_implicit_concatenated()).then_some(part),
            );
            start += line.text_len();
        }
    }
}

fn year_len(text: &str) -> Option<usize> {
    let s = text.trim_start_matches([',', ' ', '\t']);
    let digits = s.strip_prefix('(').unwrap_or(s);
    let year = digits.get(..4)?;
    if !matches!(year.parse::<u16>(), Ok(1800..=2099))
        || digits.as_bytes().get(4).is_some_and(u8::is_ascii_digit)
    {
        return None;
    }
    let end = text.len() - digits.len() + 4;
    if s.starts_with('(') {
        text[end..].starts_with(')').then_some(end + 1)
    } else {
        Some(end)
    }
}

fn scan(checker: &mut Checker<'_>, range: TextRange, mut part: Option<&StringLiteral>) {
    let text = checker.slice(range);
    if !text.contains("et al.")
        && !text
            .as_bytes()
            .windows(4)
            .any(|w| w.iter().all(u8::is_ascii_digit))
    {
        return;
    }
    let mut consumed = 0;
    for (i, c) in text.char_indices() {
        if i < consumed || (i > 0 && text[..i].ends_with(char::is_alphanumeric)) {
            continue;
        }
        let tail = &text[i..];
        let name = if c.is_uppercase() {
            tail.split(|ch: char| !ch.is_alphabetic() && !matches!(ch, '-' | '\''))
                .next()
                .unwrap_or_default()
        } else {
            ""
        };
        let suffix = &tail[name.len()..];
        let et_al = if name.is_empty() {
            suffix
        } else {
            suffix.trim_start()
        };
        let len = if let Some(rest) = et_al.strip_prefix("et al.") {
            tail.len() - rest.len() + year_len(rest).unwrap_or_default()
        } else if name.len() > 1
            && !matches!(
                name,
                "In" | "Since"
                    | "From"
                    | "Before"
                    | "After"
                    | "Until"
                    | "By"
                    | "During"
                    | "For"
                    | "Copyright"
                    | "Year"
            )
            && suffix.starts_with([' ', ',', '('])
            && let Some(n) = year_len(suffix)
        {
            name.len() + n
        } else {
            continue;
        };
        consumed = i + len;
        let citation = TextRange::at(range.start() + text[..i].text_len(), tail[..len].text_len());
        // Do not build multiple full replacement strings for one docstring.
        let fix = part
            .take()
            .and_then(|p| move_citation(checker, p, citation));
        checker.report_full(
            &RULE,
            RULE.severity,
            citation,
            "Move the citation into the docstring's References section under a dashed underline.",
            fix,
        );
    }
}

fn move_citation(checker: &Checker<'_>, part: &StringLiteral, citation: TextRange) -> Option<Fix> {
    let content = part.content_range();
    let text = checker.slice(content);
    if !part.flags.is_triple_quoted() || text.contains(['\n', '\r', '\\']) {
        return None;
    }
    let indent = indentation(checker.source(), part)?;
    let nl = checker.stylist().line_ending().as_str();
    let before = checker
        .slice(TextRange::new(content.start(), citation.start()))
        .trim_end();
    let after = checker.slice(TextRange::new(citation.end(), content.end()));
    // Joining adjacent quotes can close a triple-quoted string early.
    if before.ends_with(['\'', '"']) && after.starts_with(['\'', '"']) {
        return None;
    }
    let reference = checker.slice(citation);
    let new = format!(
        "{before}{after}{nl}{nl}{indent}References{nl}{indent}----------{nl}{indent}{reference}{nl}{indent}"
    );
    Some(Fix::unsafe_edit(Edit::range_replacement(new, content)))
}
