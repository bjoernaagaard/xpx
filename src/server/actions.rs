use lsp_types::{
    CodeAction, CodeActionKind, CodeActionParams, CodeActionTriggerKind, DocumentChanges, OneOf,
    OptionalVersionedTextDocumentIdentifier, Range, TextDocumentEdit, TextEdit, Url, WorkspaceEdit,
};
use ruff_diagnostics::Applicability;
use ruff_python_ast::token::Tokens;
use ruff_python_index::Indexer;
use ruff_python_parser::parse_module;
use ruff_source_file::LineRanges;
use ruff_text_size::{Ranged, TextLen};
use xpx::diagnostic::{Diagnostic as Finding, apply_fixes};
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
    let required = if options.unsafe_fixes {
        Applicability::Unsafe
    } else {
        Applicability::Safe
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
            // LSP ranges are half-open. A cursor at the start still matches.
            if range.start != params.range.start
                && (range.end <= params.range.start || params.range.end <= range.start)
            {
                continue;
            }
            let diagnostic = doc.diagnostic(finding);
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
                && fix.applies(required)
                && valid_fix(&doc.text, finding, options.unsafe_fixes)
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
    let explicit = params.context.only.is_some()
        || params.context.trigger_kind == Some(CodeActionTriggerKind::INVOKED);
    if explicit
        && requested(&FIX_ALL)
        && doc
            .findings
            .iter()
            .any(|d| d.fix.as_ref().is_some_and(|fix| fix.applies(required)))
    {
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

fn valid_fix(text: &str, finding: &Finding, unsafe_fixes: bool) -> bool {
    let (fixed, applied) = apply_fixes(text, std::slice::from_ref(finding), unsafe_fixes);
    applied == 1
        && fixed != text
        && u32::try_from(fixed.len()).is_ok()
        && parse_module(&fixed).is_ok()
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
    let edit = xpx::suppression::ignore_edit(text, line, index, &doc.options.as_ref()?.config, id);
    Some(TextEdit::new(
        doc.range(edit.range()),
        edit.content()?.into(),
    ))
}
