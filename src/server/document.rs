use std::path::PathBuf;

use anyhow::{Result, ensure};
use lsp_types::{
    CodeDescription, Diagnostic, DiagnosticSeverity, Hover, HoverContents, MarkupContent,
    MarkupKind, NumberOrString, Position, Range, TextDocumentContentChangeEvent, Url,
};
use ruff_source_file::{LineIndex, OneIndexed, PositionEncoding, SourceCode, SourceLocation};
use ruff_text_size::{TextRange, TextSize};
use xpx::config::Config;
use xpx::diagnostic::Diagnostic as Finding;
use xpx::registry::Severity;
use xpx::{CheckOptions, FileCheckResult};

use crate::rule_docs;

pub(super) struct Document {
    pub path: PathBuf,
    pub version: i32,
    pub text: String,
    index: LineIndex,
    pub findings: Vec<Finding>,
    pub options: Option<CheckOptions>,
}

impl Document {
    pub fn new(path: PathBuf, version: i32, text: String) -> Result<Self> {
        ensure!(u32::try_from(text.len()).is_ok(), "Document exceeds 4 GiB");
        Ok(Self {
            path,
            version,
            index: LineIndex::from_source_text(&text),
            text,
            findings: Vec::new(),
            options: None,
        })
    }

    pub fn change(
        &mut self,
        version: i32,
        changes: Vec<TextDocumentContentChangeEvent>,
    ) -> Result<()> {
        // An invalid edit must not leave the buffer half way through a batch.
        let mut text = self.text.clone();
        let mut index = self.index.clone();
        for change in changes {
            if let Some(range) = change.range {
                let start = offset(&index, &text, range.start)?;
                let end = offset(&index, &text, range.end)?;
                ensure!(start <= end, "Reversed edit range");
                text.replace_range(start..end, &change.text);
            } else {
                text = change.text;
            }
            ensure!(u32::try_from(text.len()).is_ok(), "Document exceeds 4 GiB");
            index = LineIndex::from_source_text(&text);
        }
        self.text = text;
        self.index = index;
        self.version = version;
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
            code_description: rule_docs::lookup(id).and_then(|_| {
                // Escape Markdown before URL parsing so headings aren't
                // fragments and newlines survive the URL parser's trimming.
                let content = markdown(finding)
                    .replace('%', "%25")
                    .replace('#', "%23")
                    .replace('?', "%3F")
                    .replace(' ', "%20")
                    .replace('\n', "%0A")
                    .replace('\t', "%09");
                let href =
                    Url::parse(&format!("data:text/markdown;charset=utf-8,{content}")).ok()?;
                Some(CodeDescription { href })
            }),
            source: Some("xpx".into()),
            message: finding.message.clone(),
            ..Diagnostic::default()
        }
    }

    pub fn hover(&self, position: Position) -> Option<Hover> {
        let finding = self.findings.iter().find(|finding| {
            let range = self.range(finding.range);
            range.start <= position
                && (position < range.end || range.start == range.end && position == range.start)
        })?;
        Some(Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value: markdown(finding),
            }),
            range: Some(self.range(finding.range)),
        })
    }

    pub fn refresh(&mut self, unsafe_fixes: bool) -> Result<Vec<Diagnostic>> {
        self.findings.clear();
        self.options = None;
        let config = Config::discover(std::slice::from_ref(&self.path))?;
        let (select, ignore) = config.selectors(&[], &[]);
        let options = CheckOptions {
            rule_set: config.rule_set(select, ignore, xpx::config::TypeCheckMode::Auto)?,
            min_severity: config.min_severity().unwrap_or(Severity::Hint),
            // Only the editor may opt into unsafe on-save edits.
            unsafe_fixes,
            python_version: config.python_version(),
            python: config.python().map(ToOwned::to_owned),
            config,
            ..CheckOptions::default()
        };
        let result = self.check(&options);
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
        self.options = Some(options);
        self.findings = result.diagnostics;
        self.findings.sort_by_key(|d| (d.location, d.rule.id));
        Ok(self.findings.iter().map(|d| self.diagnostic(d)).collect())
    }

    // Both publishing and fix-all analyze the same in-memory buffer. The typed
    // overlay can enter here without changing the LSP transport or edits.
    pub fn check(&self, options: &CheckOptions) -> FileCheckResult {
        xpx::check_source_with_options(&self.text, &self.path, options)
    }
}

fn markdown(finding: &Finding) -> String {
    let rule = finding.rule;
    let mut text = format!("# `{}`\n\n{}\n", rule.id, rule.summary);
    rule_docs::append_terminal_sections(&mut text, rule.fix_safety, rule_docs::lookup(rule.id));
    text
}

fn offset(index: &LineIndex, text: &str, position: Position) -> Result<usize> {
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
