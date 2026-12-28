pub mod checker;
pub mod diagnostic;
pub mod edits;
pub mod registry;
pub mod rules;
mod semantic_driver;

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use ignore::WalkBuilder;
use ignore::types::TypesBuilder;
use rayon::prelude::*;
use ruff_python_parser::parse_module;
use ruff_source_file::{LineColumn, LineIndex};
use rustc_hash::{FxHashMap, FxHashSet};

pub use ruff_diagnostics as diagnostics;
pub use ruff_python_ast as python_ast;
pub use ruff_python_codegen as python_codegen;
pub use ruff_python_edits as python_edits;
pub use ruff_python_importer as python_importer;
pub use ruff_python_index as python_index;
pub use ruff_python_parser as python_parser;
pub use ruff_python_semantic as python_semantic;
pub use ruff_python_trivia as python_trivia;
pub use ruff_source_file as source_file;
pub use ruff_text_size as text_size;

use crate::checker::Checker;
use crate::diagnostic::{Diagnostic, apply_fixes};
use crate::registry::RuleSet;

const MAX_FIX_ITERATIONS: usize = 10;

#[derive(Debug, Clone)]
pub struct SyntaxDiagnostic {
    pub path: PathBuf,
    pub location: LineColumn,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct FileIoError {
    pub path: PathBuf,
    pub message: String,
}

#[derive(Debug, Clone, Default)]
pub struct CheckOptions {
    pub rule_set: RuleSet,
    pub fix: bool,
    pub unsafe_fixes: bool,
    pub capture_sources: bool,
}

#[derive(Debug, Default)]
pub struct CheckSummary {
    pub files_checked: usize,
    pub fixes_applied: usize,
    pub io_errors: Vec<FileIoError>,
    pub syntax_errors: Vec<SyntaxDiagnostic>,
    pub fix_warnings: Vec<String>,
    pub diagnostics: Vec<Diagnostic>,
    pub sources: FxHashMap<PathBuf, String>,
}

#[derive(Debug, Default)]
pub struct FileCheckResult {
    pub io_error: Option<FileIoError>,
    pub syntax_error: Option<SyntaxDiagnostic>,
    pub fix_warnings: Vec<String>,
    pub diagnostics: Vec<Diagnostic>,
    pub fixes_applied: usize,
    pub source: Option<String>,
}

pub fn collect_python_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let (files, errors) = collect_python_files_with_errors(paths)?;
    if let Some(err) = errors.into_iter().next() {
        anyhow::bail!("{}: {}", err.path.display(), err.message);
    }
    Ok(files)
}

pub fn collect_python_files_with_errors(
    paths: &[PathBuf],
) -> Result<(Vec<PathBuf>, Vec<FileIoError>)> {
    let mut types = TypesBuilder::new();
    types.add_defaults();
    types.select("py");
    let matcher = types
        .build()
        .context("failed to build Python file matcher")?;

    let mut files = Vec::new();
    let mut io_errors = Vec::new();
    let mut seen_canonical: FxHashSet<PathBuf> = FxHashSet::default();

    let mut push_unique = |path: PathBuf| {
        let key = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if seen_canonical.insert(key) {
            files.push(path);
        }
    };

    for root in paths {
        if !root.exists() {
            io_errors.push(FileIoError {
                path: root.clone(),
                message: "path does not exist".to_string(),
            });
            continue;
        }
        if root.is_file() {
            push_unique(root.clone());
            continue;
        }
        let walker = WalkBuilder::new(root).types(matcher.clone()).build();
        for entry in walker {
            match entry {
                Ok(entry) => {
                    if entry.file_type().is_some_and(|ft| ft.is_file()) {
                        push_unique(entry.into_path());
                    }
                }
                Err(err) => {
                    io_errors.push(FileIoError {
                        path: root.clone(),
                        message: err.to_string(),
                    });
                }
            }
        }
    }
    files.sort();
    Ok((files, io_errors))
}

pub fn check_source(source: &str, path: &Path, rule_set: &RuleSet) -> FileCheckResult {
    let parsed = match parse_module(source) {
        Ok(parsed) => parsed,
        Err(err) => {
            let locator = LineIndex::from_source_text(source);
            let location = locator.line_column(err.location.start(), source);
            return FileCheckResult {
                syntax_error: Some(SyntaxDiagnostic {
                    path: path.to_path_buf(),
                    location,
                    message: err.error.to_string(),
                }),
                ..FileCheckResult::default()
            };
        }
    };

    let diagnostics =
        Checker::check_module(parsed.syntax(), parsed.tokens(), source, path, rule_set);

    FileCheckResult {
        diagnostics,
        ..FileCheckResult::default()
    }
}

pub fn check_file(path: &Path, options: &CheckOptions) -> FileCheckResult {
    let mut current_source = match fs::read_to_string(path) {
        Ok(src) => src,
        Err(err) => {
            return FileCheckResult {
                io_error: Some(FileIoError {
                    path: path.to_path_buf(),
                    message: err.to_string(),
                }),
                ..FileCheckResult::default()
            };
        }
    };

    let mut result = check_source(&current_source, path, &options.rule_set);
    let mut total_applied = 0;

    if options.fix && result.syntax_error.is_none() {
        for _ in 0..MAX_FIX_ITERATIONS {
            if result.diagnostics.is_empty() {
                break;
            }
            let (updated, applied) =
                apply_fixes(&current_source, &result.diagnostics, options.unsafe_fixes);
            if applied == 0 || updated == current_source {
                break;
            }
            // Single parse+check pass: reject the iteration if it introduces any syntax error.
            let next = check_source(&updated, path, &options.rule_set);
            if let Some(err) = &next.syntax_error {
                result.fix_warnings.push(format!(
                    "skipped autofix pass for {} (produced invalid Python: {})",
                    path.display(),
                    err.message
                ));
                break;
            }
            current_source = updated;
            total_applied += applied;
            result = next;
        }

        if total_applied > 0 {
            if let Err(err) = fs::write(path, &current_source) {
                return FileCheckResult {
                    io_error: Some(FileIoError {
                        path: path.to_path_buf(),
                        message: format!("failed to write fixed file: {err}"),
                    }),
                    ..FileCheckResult::default()
                };
            }
            result.fixes_applied = total_applied;
        }
    }

    if options.capture_sources && !result.diagnostics.is_empty() {
        result.source = Some(current_source);
    }

    result
}

pub fn check_paths(paths: &[PathBuf], options: &CheckOptions) -> Result<CheckSummary> {
    let (files, mut io_errors) = collect_python_files_with_errors(paths)?;
    let results: Vec<(PathBuf, FileCheckResult)> = files
        .par_iter()
        .map(|path| (path.clone(), check_file(path, options)))
        .collect();

    let mut summary = CheckSummary {
        files_checked: files.len(),
        ..CheckSummary::default()
    };

    for (path, result) in results {
        summary.fixes_applied += result.fixes_applied;
        if let Some(err) = result.io_error {
            io_errors.push(err);
        }
        if let Some(err) = result.syntax_error {
            summary.syntax_errors.push(err);
        }
        summary.fix_warnings.extend(result.fix_warnings);
        if let Some(src) = result.source {
            summary.sources.insert(path, src);
        }
        summary.diagnostics.extend(result.diagnostics);
    }

    io_errors.sort_by(|a, b| a.path.cmp(&b.path).then(a.message.cmp(&b.message)));
    summary.io_errors = io_errors;
    summary
        .syntax_errors
        .sort_by(|a, b| a.path.cmp(&b.path).then(a.location.cmp(&b.location)));
    summary.diagnostics.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then(a.location.cmp(&b.location))
            .then(a.rule.id.cmp(b.rule.id))
    });

    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_syntax_error_with_location() {
        let result = check_source(
            "x = 1\ndef broken(:\n    pass\n",
            Path::new("broken.py"),
            &RuleSet::default(),
        );
        let err = result.syntax_error.expect("invalid python should error");
        assert_eq!(err.location.line.get(), 2);
    }

    #[test]
    fn skips_inactive_packs_when_library_not_imported() {
        let parsed =
            parse_module("from .arch import arch_model\nres = arch_model(y)\n").expect("valid");
        let imported = semantic_driver::collect_imported_modules(&parsed.syntax().body);
        let active = RuleSet::default().active_packs(&imported);
        assert!(
            !active.contains(crate::registry::Pack::Arch),
            "relative import must not activate external packs"
        );
    }
}
