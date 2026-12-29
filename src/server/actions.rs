use std::sync::LazyLock;

use lsp_types::{
    CodeAction, CodeActionKind, CodeActionParams, DocumentChanges, OneOf,
    OptionalVersionedTextDocumentIdentifier, Range, TextDocumentEdit, TextEdit, Url, WorkspaceEdit,
};
use regex::Regex;
use ruff_diagnostics::Applicability;
use ruff_python_ast::token::Tokens;
use ruff_python_index::Indexer;
use ruff_python_parser::parse_module;
use ruff_source_file::LineRanges;
use ruff_text_size::{Ranged, TextLen, TextRange};
use xpx::diagnostic::Diagnostic as Finding;
use xpx::registry::Pack;

use super::document::Document;

pub(super) const FIX_ALL: CodeActionKind = CodeActionKind::new("source.fixAll.xpx");

pub(super) fn actions(
    doc: &Document,
    params: &CodeActionParams,
    versioned: bool,
) -> Vec<CodeAction> {
    let Some(options) = &doc.options else {
        return Vec::new();
    };
    let uri = &params.text_document.uri;
    let requested = |kind: &CodeActionKind| {
        params.context.only.as_ref().is_none_or(|only| {
            only.iter().any(|parent| {
                kind.as_str()
                    .strip_prefix(parent.as_str())
                    .is_some_and(|tail| tail.is_empty() || tail.starts_with('.'))
            })
        })
    };
    let mut result = Vec::new();
    if requested(&CodeActionKind::QUICKFIX) {
        let syntax = std::cell::LazyCell::new(|| {
            let parsed = parse_module(&doc.text).ok()?;
            let (_, tokens) = parsed.into_parts();
            let index = Indexer::from_tokens(&tokens, &doc.text);
            Some((tokens, index))
        });
        for finding in &doc.findings {
            let range = doc.range(finding.range);
            if range.end < params.range.start || params.range.end < range.start {
                continue;
            }
            let diagnostic = doc.diagnostic(finding);
            if !params.context.diagnostics.is_empty()
                && !params.context.diagnostics.iter().any(|d| {
                    d.range == range
                        && d.code == diagnostic.code
                        && d.source.as_deref().is_none_or(|s| s == "xpx")
                })
            {
                continue;
            }
            let quickfix = |title, edits, preferred| CodeAction {
                title,
                kind: Some(CodeActionKind::QUICKFIX),
                diagnostics: Some(vec![diagnostic.clone()]),
                edit: Some(workspace_edit(uri, doc.version, edits, versioned)),
                is_preferred: Some(preferred),
                ..CodeAction::default()
            };
            let id = finding.rule.id;
            if let Some(fix) = &finding.fix
                && fix.applies(if options.unsafe_fixes {
                    Applicability::Unsafe
                } else {
                    Applicability::Safe
                })
            {
                let safe = fix.applicability() == Applicability::Safe;
                let label = if safe { "Fix" } else { "Fix (unsafe)" };
                let edits = fix
                    .edits()
                    .iter()
                    .map(|edit| {
                        TextEdit::new(
                            doc.range(edit.range()),
                            edit.content().unwrap_or_default().into(),
                        )
                    })
                    .collect();
                result.push(quickfix(format!("{label} {id}"), edits, safe));
            }
            if finding.rule.pack != Pack::Xpx
                && let Some((tokens, index)) = syntax.as_ref()
                && let Some(edit) = ignore_edit(doc, finding, tokens, index)
            {
                result.push(quickfix(
                    format!("Ignore {id} on this line"),
                    vec![edit],
                    false,
                ));
            }
        }
    }
    if requested(&FIX_ALL) && doc.findings.iter().any(|d| d.fix.is_some()) {
        let mut options = options.clone();
        options.fix = true;
        if let Some(diff) = doc.check(&options).diff {
            let range = Range::new(
                lsp_types::Position::default(),
                doc.position(doc.text.text_len()),
            );
            let edit = TextEdit::new(range, diff.fixed);
            result.push(CodeAction {
                title: if options.unsafe_fixes {
                    "Fix all xpx issues (including unsafe fixes)"
                } else {
                    "Fix all safe xpx issues"
                }
                .into(),
                kind: Some(FIX_ALL),
                edit: Some(workspace_edit(uri, doc.version, vec![edit], versioned)),
                ..CodeAction::default()
            });
        }
    }
    result
}

fn workspace_edit(uri: &Url, version: i32, edits: Vec<TextEdit>, versioned: bool) -> WorkspaceEdit {
    if !versioned {
        return WorkspaceEdit::new([(uri.clone(), edits)].into());
    }
    let change = TextDocumentEdit {
        text_document: OptionalVersionedTextDocumentIdentifier::new(uri.clone(), version),
        edits: edits.into_iter().map(OneOf::Left).collect(),
    };
    WorkspaceEdit {
        document_changes: Some(DocumentChanges::Edits(vec![change])),
        ..WorkspaceEdit::default()
    }
}

fn ignore_edit(
    doc: &Document,
    finding: &Finding,
    tokens: &Tokens,
    index: &Indexer,
) -> Option<TextEdit> {
    static DIRECTIVE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"#[ \t]*xpx:[ \t]*ignore[ \t]*\[([^\]#]+)\]")
            .expect("static xpx directive pattern must compile")
    });
    let text = &doc.text;
    let id = finding.rule.id;
    let mut line = text.line_range(finding.range.start());
    // A directive belongs after the whole continued line or string. Never
    // splice a comment into a literal, including a literal containing '#'.
    loop {
        let end = line.end();
        if let Some(string) = index.interpolated_string_ranges().outermost(end) {
            line = text.line_range(string.end());
        } else if let Some(token) = tokens
            .at_offset(end)
            .find(|token| token.start() < end && token.end() > end)
        {
            line = text.line_range(token.end());
        } else if index
            .continuation_line_starts()
            .binary_search(&line.start())
            .is_ok()
        {
            let next = text.full_line_end(end);
            if next <= end {
                return None;
            }
            line = text.line_range(next);
        } else {
            break;
        }
    }
    if let Some(comment) = index.comment_ranges().comments_in_range(line).last()
        && let Some(list) = DIRECTIVE
            .captures(&text[*comment])
            .and_then(|caps| caps.get(1))
    {
        let insert = comment.start() + ruff_text_size::TextSize::try_from(list.end()).ok()?;
        return Some(TextEdit::new(
            doc.range(TextRange::empty(insert)),
            format!(", {id}"),
        ));
    }
    Some(TextEdit::new(
        doc.range(TextRange::empty(line.end())),
        format!("  # xpx: ignore[{id}]"),
    ))
}
