use std::cell::OnceCell;
use std::time::{Duration, Instant};

use lsp_types::{
    CodeAction, CodeActionKind, CodeActionParams, CodeActionTriggerKind, DocumentChanges, OneOf,
    OptionalVersionedTextDocumentIdentifier, Range, TextDocumentEdit, TextEdit, Url, WorkspaceEdit,
};
use ruff_diagnostics::Applicability;
use ruff_python_parser::parse_module;
use ruff_source_file::SourceCode;
use ruff_text_size::{Ranged, TextLen};
use xpx::diagnostic::{Diagnostic as Finding, apply_fixes};
use xpx::registry::Pack;
use xpx::suppression::IgnoreEdits;

use super::document::Document;

pub(super) const FIX_ALL: CodeActionKind = CodeActionKind::new("source.fixAll.xpx");

pub(super) struct Actions {
    params: CodeActionParams,
    next: usize,
    syntax: OnceCell<Option<IgnoreEdits>>,
    result: Vec<CodeAction>,
}

impl Actions {
    pub fn new(params: CodeActionParams) -> Self {
        Self {
            params,
            next: 0,
            syntax: OnceCell::new(),
            result: Vec::new(),
        }
    }

    /// Yield between validations so cancellation, edits and disconnects can
    /// interrupt a large selection without losing work on unrelated input.
    pub fn advance(
        &mut self,
        doc: &Document,
        versioned: bool,
        #[cfg(feature = "typed")] buffers: &std::sync::Arc<xpx::types::overlay::OpenBuffers>,
    ) -> Option<Vec<CodeAction>> {
        let Some(options) = &doc.options else {
            return Some(Vec::new());
        };
        let required = if options.unsafe_fixes {
            Applicability::Unsafe
        } else {
            Applicability::Safe
        };
        if requested(&self.params, &CodeActionKind::QUICKFIX) {
            let start = Instant::now();
            while let Some(finding) = doc.findings.get(self.next) {
                self.next += 1;
                if intersects(self.params.range, doc.range(finding.range)) {
                    self.quickfixes(doc, finding, options, required, versioned);
                }
                if start.elapsed() >= Duration::from_millis(5) {
                    return None;
                }
            }
        }
        let params = &self.params;
        let uri = &params.text_document.uri;
        let explicit = params.context.only.is_some()
            || params.context.trigger_kind == Some(CodeActionTriggerKind::INVOKED);
        if explicit
            && requested(params, &FIX_ALL)
            && doc
                .findings
                .iter()
                .any(|d| d.fix.as_ref().is_some_and(|fix| fix.applies(required)))
        {
            let mut options = options.clone();
            options.fix = true;
            if let Some(diff) = doc
                .check(
                    &options,
                    #[cfg(feature = "typed")]
                    buffers,
                )
                .diff
            {
                let range = Range::new(
                    lsp_types::Position::default(),
                    doc.position(doc.text.text_len()),
                );
                let edit = TextEdit::new(range, diff.fixed);
                self.result.push(CodeAction {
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
        Some(std::mem::take(&mut self.result))
    }

    fn quickfixes(
        &mut self,
        doc: &Document,
        finding: &Finding,
        options: &xpx::CheckOptions,
        required: Applicability,
        versioned: bool,
    ) {
        let uri = &self.params.text_document.uri;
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
            self.result
                .push(quickfix(format!("{label} {id}"), edits, safe));
        }
        if finding.rule.pack != Pack::Xpx
            && let Some(syntax) = self.syntax.get_or_init(|| {
                let parsed = parse_module(&doc.text).ok()?;
                Some(IgnoreEdits::new(&doc.text, parsed.tokens(), &doc.index))
            })
            && let Some(edit) = syntax.edit(
                &SourceCode::new(&doc.text, &doc.index),
                &options.config,
                finding,
            )
        {
            self.result.push(quickfix(
                format!("Ignore {id} on this line"),
                vec![TextEdit::new(
                    doc.range(edit.range()),
                    edit.content().unwrap_or_default().into(),
                )],
                false,
            ));
        }
    }
}

fn requested(params: &CodeActionParams, kind: &CodeActionKind) -> bool {
    params.context.only.as_ref().is_none_or(|only| {
        only.iter().any(|parent| {
            kind.as_str()
                .strip_prefix(parent.as_str())
                .is_some_and(|tail| tail.is_empty() || tail.starts_with('.'))
        })
    })
}

fn intersects(selection: Range, range: Range) -> bool {
    if selection.start == selection.end {
        return range.start <= selection.start && selection.start <= range.end;
    }
    range.start == selection.start || (range.start < selection.end && selection.start < range.end)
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
