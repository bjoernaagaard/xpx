use std::fmt::Write as _;
use std::path::PathBuf;
#[cfg(feature = "typed")]
use std::sync::Arc;
#[cfg(feature = "typed")]
use xpx::types::overlay::OpenBuffers;

use anyhow::{Result, ensure};
use lsp_types::{
    CodeDescription, Diagnostic, DiagnosticSeverity, Hover, HoverContents, MarkupContent,
    MarkupKind, NumberOrString, Position, Range, TextDocumentContentChangeEvent, Url,
};
use ruff_source_file::{LineIndex, OneIndexed, PositionEncoding, SourceCode, SourceLocation};
use ruff_text_size::{TextRange, TextSize};
use rustc_hash::FxHashSet;
use xpx::config::Config;
use xpx::diagnostic::Diagnostic as Finding;
use xpx::registry::Severity;
use xpx::{CheckOptions, FileCheckResult};

use crate::rule_docs;

pub(super) struct Document {
    path: PathBuf,
    pub version: i32,
    synchronized: bool,
    pub text: String,
    pub index: LineIndex,
    pub findings: Vec<Finding>,
    pub options: Option<CheckOptions>,
    #[cfg(feature = "typed")]
    pub used_types: bool,
    #[cfg(feature = "typed")]
    workspace: Option<PathBuf>,
}

impl Document {
    pub fn new(path: PathBuf, version: i32, text: String) -> Result<Self> {
        ensure!(u32::try_from(text.len()).is_ok(), "Document exceeds 4 GiB");
        Ok(Self {
            path,
            version,
            synchronized: true,
            index: LineIndex::from_source_text(&text),
            text,
            findings: Vec::new(),
            options: None,
            #[cfg(feature = "typed")]
            used_types: false,
            #[cfg(feature = "typed")]
            workspace: None,
        })
    }

    pub fn save(&mut self, text: Option<String>) -> Result<()> {
        self.options = None;
        if self.synchronized
            && let Some(text) = text
        {
            *self = Self::new(self.path.clone(), self.version, text)?;
        }
        Ok(())
    }

    pub fn desynchronize(&mut self) {
        self.synchronized = false;
        self.findings.clear();
        self.options = None;
    }

    pub fn change(&mut self, changes: Vec<TextDocumentContentChangeEvent>) -> Result<()> {
        // A full replacement supersedes all earlier edits, including a lost
        // incremental update. Never apply a delta to an unknown base.
        let replacement = changes.iter().rposition(|change| change.range.is_none());
        ensure!(
            self.synchronized || replacement.is_some(),
            "Awaiting a full document after an invalid edit"
        );
        for change in changes.into_iter().skip(replacement.unwrap_or_default()) {
            if let Some(range) = change.range {
                let start = offset(&self.index, &self.text, range.start)?;
                let end = offset(&self.index, &self.text, range.end)?;
                ensure!(start <= end, "Reversed edit range");
                self.text.replace_range(start..end, &change.text);
            } else {
                self.text = change.text;
            }
            ensure!(
                u32::try_from(self.text.len()).is_ok(),
                "Document exceeds 4 GiB"
            );
            self.index = LineIndex::from_source_text(&self.text);
        }
        self.synchronized = true;
        Ok(())
    }

    pub fn position(&self, offset: TextSize) -> Position {
        let loc = self
            .index
            .source_location(offset, &self.text, PositionEncoding::Utf16);
        Position::new(
            u32::try_from(loc.line.to_zero_indexed())
                .expect("line fits in the document byte length"),
            u32::try_from(loc.character_offset.to_zero_indexed())
                .expect("column fits in the document byte length"),
        )
    }

    pub fn range(&self, range: TextRange) -> Range {
        Range::new(self.position(range.start()), self.position(range.end()))
    }

    pub fn diagnostic(&self, finding: &Finding) -> Diagnostic {
        let id = finding.rule.id;
        let severity = match finding.severity {
            Severity::Error => DiagnosticSeverity::ERROR,
            Severity::Warning => DiagnosticSeverity::WARNING,
            Severity::Info => DiagnosticSeverity::INFORMATION,
            Severity::Hint => DiagnosticSeverity::HINT,
        };
        Diagnostic {
            range: self.range(finding.range),
            severity: Some(severity),
            code: Some(NumberOrString::String(id.to_owned())),
            code_description: explanation_link(id),
            source: Some("xpx".into()),
            message: finding.message.clone(),
            ..Diagnostic::default()
        }
    }

    pub fn hover(&self, position: Position) -> Option<Hover> {
        let mut seen = FxHashSet::default();
        let mut value = String::new();
        let mut overlap: Option<Range> = None;
        for finding in &self.findings {
            let range = self.range(finding.range);
            if position < range.start || (position >= range.end && position != range.start) {
                continue;
            }
            // Only the intersection is covered by all of the displayed rules.
            let shared = overlap.get_or_insert(range);
            shared.start = shared.start.max(range.start);
            shared.end = shared.end.min(range.end);

            let rule = finding.rule;
            if seen.insert(rule.id) {
                if !value.is_empty() {
                    value.push_str("\n---\n\n");
                }
                let _ = writeln!(value, "# `{}`\n\n{}", rule.id, rule.summary);
                rule_docs::append_terminal_sections(
                    &mut value,
                    rule.fix_safety,
                    rule_docs::lookup(rule.id),
                );
            }
        }
        Some(Hover {
            range: Some(overlap?),
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value,
            }),
        })
    }

    #[cfg(feature = "typed")]
    pub fn buffer(&self) -> Option<(&std::path::Path, &str)> {
        self.synchronized.then_some((&self.path, &self.text))
    }

    fn discover_options(
        &self,
        unsafe_fixes: bool,
        #[cfg(feature = "typed")] mode: xpx::config::TypeCheckMode,
    ) -> Result<CheckOptions> {
        #[cfg(not(feature = "typed"))]
        let mode = xpx::config::TypeCheckMode::Auto;
        let config = Config::discover(std::slice::from_ref(&self.path))?;
        let (select, ignore) = config.selectors(&[], &[]);
        Ok(CheckOptions {
            rule_set: config.rule_set(select, ignore, mode)?,
            #[cfg(feature = "typed")]
            type_check: mode,
            min_severity: config.min_severity().unwrap_or(Severity::Hint),
            // Only the editor may opt into unsafe on-save edits.
            unsafe_fixes,
            python_version: config.python_version(),
            #[cfg(not(feature = "typed"))]
            python: config.python().map(ToOwned::to_owned),
            #[cfg(feature = "typed")]
            python: config.python().map(|path| config.project_root().join(path)),
            config,
            ..CheckOptions::default()
        })
    }

    pub fn refresh(
        &mut self,
        unsafe_fixes: bool,
        roots: &[PathBuf],
        #[cfg(feature = "typed")] mode: xpx::config::TypeCheckMode,
        #[cfg(feature = "typed")] buffers: &Arc<OpenBuffers>,
    ) -> Result<Vec<Diagnostic>> {
        self.findings.clear();
        #[cfg(feature = "typed")]
        {
            self.used_types = false;
        }
        if !self.synchronized {
            return Ok(Vec::new());
        }
        let options = match self.options.take() {
            Some(options) => options,
            None => self.discover_options(
                unsafe_fixes,
                #[cfg(feature = "typed")]
                mode,
            )?,
        };
        let config = &options.config;
        let mut root = config.project_root();
        if root.as_os_str().is_empty()
            && let Some(workspace) = roots.iter().find(|dir| self.path.starts_with(dir))
        {
            root = workspace;
        }
        // Standalone files have no project-relative ancestors to exclude.
        if !root.as_os_str().is_empty()
            && root.parent().is_some()
            && config.is_excluded_entry(&self.path, root, false)
        {
            self.options = Some(options);
            return Ok(Vec::new());
        }
        #[cfg(feature = "typed")]
        {
            self.workspace = (!root.as_os_str().is_empty()).then(|| root.to_path_buf());
        }
        let result = self.check(
            &options,
            #[cfg(feature = "typed")]
            buffers,
        );
        #[cfg(feature = "typed")]
        {
            self.used_types = result.used_types;
        }
        self.options = Some(options);
        if let Some(error) = result.io_error {
            anyhow::bail!("{}", error.message);
        }
        ensure!(
            result.notebook.is_none(),
            "Expected Python source, not a notebook"
        );
        if let Some(error) = result.syntax_error {
            let line = error.location.line;
            let bom = usize::from(line == OneIndexed::MIN && self.text.starts_with('\u{feff}'));
            let position = self.position(self.index.offset(
                SourceLocation {
                    line,
                    character_offset: error.location.column.saturating_add(bom),
                },
                &self.text,
                PositionEncoding::Utf32,
            ));
            return Ok(vec![Diagnostic {
                range: Range::new(position, position),
                severity: Some(DiagnosticSeverity::ERROR),
                source: Some("xpx".into()),
                message: error.message,
                ..Diagnostic::default()
            }]);
        }
        self.findings = result.diagnostics;
        self.findings.sort_by_key(|d| (d.location, d.rule.id));
        Ok(self.findings.iter().map(|d| self.diagnostic(d)).collect())
    }

    #[cfg(not(feature = "typed"))]
    pub fn check(&self, options: &CheckOptions) -> FileCheckResult {
        xpx::check_source_with_options(&self.text, &self.path, options)
    }

    #[cfg(feature = "typed")]
    pub fn check(&self, options: &CheckOptions, buffers: &Arc<OpenBuffers>) -> FileCheckResult {
        xpx::check_open_document(
            &self.text,
            &self.path,
            options,
            buffers,
            self.workspace.as_deref(),
        )
    }
}

// Keep full docs in hover. Diagnostics carry only the opening paragraph,
// encoded once per embedded rule, even across document versions.
fn explanation_link(id: &str) -> Option<CodeDescription> {
    let doc = rule_docs::lookup(id)?;
    let href = doc.explanation_uri.get_or_init(|| {
        let mut url = Url::parse("data:text/markdown;charset=utf-8,").ok()?;
        url.query_pairs_mut()
            .append_key_only(doc.explanation.split("\n\n").next()?);
        let encoded = url.query()?.replace('+', "%20");
        Url::parse(&format!(
            "data:text/markdown;charset=utf-8,%23%20{id}%0A%0A%23%23%20Explanation%0A%0A{encoded}"
        ))
        .ok()
    });
    href.clone().map(|href| CodeDescription { href })
}

fn offset(index: &LineIndex, text: &str, position: Position) -> Result<usize> {
    if position.line as usize == index.line_count() && position.character == 0 {
        return Ok(text.len());
    }
    ensure!(
        (position.line as usize) < index.line_count(),
        "Invalid edit line"
    );
    let line = OneIndexed::from_zero_indexed(position.line as usize);
    let location = SourceLocation {
        line,
        character_offset: OneIndexed::from_zero_indexed(position.character as usize),
    };
    let offset = index.offset(location, text, PositionEncoding::Utf16);
    let end = SourceCode::new(text, index).line_end_exclusive(line);
    let offset = offset.min(end);
    ensure!(
        index
            .source_location(offset, text, PositionEncoding::Utf16)
            .character_offset
            <= location.character_offset,
        "Edit splits a UTF-16 surrogate pair"
    );
    Ok(offset.to_usize())
}
