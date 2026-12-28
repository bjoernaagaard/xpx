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
use crate::diagnostic::{Diagnostic, apply_fixes_refs_with_edits, apply_fixes_with_edits};
use crate::registry::RuleSet;
use ruff_diagnostics::Edit;
use ruff_text_size::{Ranged, TextRange, TextSize};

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixWarning {
    pub path: PathBuf,
    pub rule: Option<&'static str>,
    pub line: Option<usize>,
    pub message: String,
}

impl std::fmt::Display for FixWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.path.display())?;
        if let Some(line) = self.line {
            write!(f, ":{line}")?;
        }
        if let Some(rule) = self.rule {
            write!(f, ": [{rule}] {}", self.message)
        } else {
            write!(f, ": {}", self.message)
        }
    }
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
    pub fix_warnings: Vec<FixWarning>,
    pub diagnostics: Vec<Diagnostic>,
    pub sources: FxHashMap<PathBuf, String>,
}

#[derive(Debug, Default)]
pub struct FileCheckResult {
    pub io_error: Option<FileIoError>,
    pub syntax_error: Option<SyntaxDiagnostic>,
    pub fix_warnings: Vec<FixWarning>,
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
    let initial_source = match fs::read_to_string(path) {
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

    let (current_source, mut result) = if options.fix {
        run_fix_loop(initial_source, path, options.unsafe_fixes, |src| {
            check_source(src, path, &options.rule_set)
        })
    } else {
        let res = check_source(&initial_source, path, &options.rule_set);
        (initial_source, res)
    };

    if options.fix
        && result.fixes_applied > 0
        && let Err(err) = fs::write(path, &current_source)
    {
        return FileCheckResult {
            io_error: Some(FileIoError {
                path: path.to_path_buf(),
                message: format!("failed to write fixed file: {err}"),
            }),
            ..FileCheckResult::default()
        };
    }

    if options.capture_sources && !result.diagnostics.is_empty() {
        result.source = Some(current_source);
    }

    result
}

fn run_fix_loop<F>(
    mut current_source: String,
    path: &Path,
    unsafe_fixes: bool,
    mut check: F,
) -> (String, FileCheckResult)
where
    F: FnMut(&str) -> FileCheckResult,
{
    let mut result = check(&current_source);
    if result.syntax_error.is_some() {
        return (current_source, result);
    }

    let mut total_applied = 0usize;
    // Each warning is tracked alongside its diagnostic range (mapped across accepted edits) so
    // retrying a diagnostic refreshes or clears only that diagnostic's warning without dropping
    // unrelated failures from the same rule.
    let mut tracked_warnings: Vec<(Option<TextRange>, FixWarning)> = Vec::new();

    for _ in 0..MAX_FIX_ITERATIONS {
        if result.diagnostics.is_empty() {
            break;
        }
        let eligible_keys: FxHashSet<(&'static str, TextRange)> = result
            .diagnostics
            .iter()
            .filter(|d| is_fix_eligible(d, unsafe_fixes))
            .map(|d| (d.rule.id, d.range))
            .collect();
        if eligible_keys.is_empty() {
            break;
        }
        let (updated, applied, applied_edits) =
            apply_fixes_with_edits(&current_source, &result.diagnostics, unsafe_fixes);
        if applied == 0 || updated == current_source {
            break;
        }
        tracked_warnings.retain(|(range, warning)| {
            !range.is_some_and(|r| {
                warning
                    .rule
                    .is_some_and(|rule| eligible_keys.contains(&(rule, r)))
            })
        });
        // Single parse+check pass: if the combined pass introduces a syntax error, isolate and
        // skip only the offending fix(es) so valid fixes in the same pass still apply.
        let next = check(&updated);
        if let Some(err) = next.syntax_error {
            let (isolated_source, isolated_applied, isolated_edits, skipped_warnings) =
                isolate_valid_fixes(
                    &current_source,
                    path,
                    &result.diagnostics,
                    unsafe_fixes,
                    &err.message,
                );
            tracked_warnings.extend(skipped_warnings);
            if isolated_applied == 0 || isolated_source == current_source {
                break;
            }
            remap_tracked_warnings(&mut tracked_warnings, &isolated_edits);
            current_source = isolated_source;
            total_applied += isolated_applied;
            result = check(&current_source);
            if result.syntax_error.is_some() {
                break;
            }
            continue;
        }
        remap_tracked_warnings(&mut tracked_warnings, &applied_edits);
        current_source = updated;
        total_applied += applied;
        result = next;
    }

    result.fixes_applied = total_applied;
    result
        .fix_warnings
        .extend(tracked_warnings.into_iter().map(|(_, w)| w));
    (current_source, result)
}

fn remap_tracked_warnings(
    warnings: &mut [(Option<TextRange>, FixWarning)],
    applied_edits: &[Edit],
) {
    if applied_edits.is_empty() {
        return;
    }
    for (range, _) in warnings.iter_mut() {
        if let Some(current) = *range {
            *range = remap_range_after_edits(current, applied_edits);
        }
    }
}

fn remap_range_after_edits(range: TextRange, applied_edits: &[Edit]) -> Option<TextRange> {
    let mut start = isize::try_from(range.start().to_usize()).ok()?;
    let mut end = isize::try_from(range.end().to_usize()).ok()?;
    for edit in applied_edits {
        if edit.end() <= range.start() {
            let old_len = isize::try_from(edit.range().len().to_usize()).ok()?;
            let new_len = isize::try_from(edit.content().map_or(0, str::len)).ok()?;
            let delta = new_len - old_len;
            start += delta;
            end += delta;
        } else if edit.start() < range.end() {
            return None;
        }
    }
    let new_start = TextSize::try_from(usize::try_from(start).ok()?).ok()?;
    let new_end = TextSize::try_from(usize::try_from(end).ok()?).ok()?;
    Some(TextRange::new(new_start, new_end))
}

fn is_fix_eligible(diag: &Diagnostic, unsafe_fixes: bool) -> bool {
    diag.fix
        .as_ref()
        .is_some_and(|fix| match fix.applicability() {
            ruff_diagnostics::Applicability::Safe => true,
            ruff_diagnostics::Applicability::Unsafe => unsafe_fixes,
            ruff_diagnostics::Applicability::DisplayOnly => false,
        })
}

type IsolatedPass = (
    String,
    usize,
    Vec<Edit>,
    Vec<(Option<TextRange>, FixWarning)>,
);

fn isolate_valid_fixes(
    source: &str,
    path: &Path,
    diagnostics: &[Diagnostic],
    unsafe_fixes: bool,
    combined_error: &str,
) -> IsolatedPass {
    let eligible: Vec<&Diagnostic> = diagnostics
        .iter()
        .filter(|d| is_fix_eligible(d, unsafe_fixes))
        .collect();

    if eligible.len() == 1 {
        let diag = eligible[0];
        return (
            source.to_string(),
            0,
            Vec::new(),
            vec![(
                Some(diag.range),
                FixWarning {
                    path: path.to_path_buf(),
                    rule: Some(diag.rule.id),
                    line: Some(diag.location.line.get()),
                    message: format!("skipped autofix (produced invalid Python: {combined_error})"),
                },
            )],
        );
    }

    let mut accepted: Vec<&Diagnostic> = Vec::with_capacity(eligible.len());
    let mut accepted_source = source.to_string();
    let mut accepted_count = 0usize;
    let mut accepted_edits = Vec::new();
    let mut warnings = Vec::new();

    for &diag in &eligible {
        accepted.push(diag);
        let (trial_source, trial_count, trial_edits) =
            apply_fixes_refs_with_edits(source, &accepted, unsafe_fixes);
        if trial_count == accepted_count || trial_source == accepted_source {
            // Conflicted with an already-accepted fix or was a no-op duplicate in this pass.
            accepted.pop();
            continue;
        }
        match parse_module(&trial_source) {
            Ok(_) => {
                accepted_source = trial_source;
                accepted_count = trial_count;
                accepted_edits = trial_edits;
            }
            Err(err) => {
                accepted.pop();
                warnings.push((
                    Some(diag.range),
                    FixWarning {
                        path: path.to_path_buf(),
                        rule: Some(diag.rule.id),
                        line: Some(diag.location.line.get()),
                        message: format!(
                            "skipped autofix (produced invalid Python: {})",
                            err.error
                        ),
                    },
                ));
            }
        }
    }

    if accepted_count == 0 && warnings.is_empty() {
        warnings.push((
            None,
            FixWarning {
                path: path.to_path_buf(),
                rule: None,
                line: None,
                message: format!(
                    "skipped autofix pass (produced invalid Python: {combined_error})"
                ),
            },
        ));
    }

    (accepted_source, accepted_count, accepted_edits, warnings)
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
    summary.fix_warnings.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then(a.line.cmp(&b.line))
            .then(a.rule.cmp(&b.rule))
            .then(a.message.cmp(&b.message))
    });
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

    fn synthetic_check(
        src: &str,
        path: &Path,
        build: impl FnOnce(&str) -> Vec<Diagnostic>,
    ) -> FileCheckResult {
        if let Err(err) = parse_module(src) {
            let locator = LineIndex::from_source_text(src);
            return FileCheckResult {
                syntax_error: Some(SyntaxDiagnostic {
                    path: path.to_path_buf(),
                    location: locator.line_column(err.location.start(), src),
                    message: err.error.to_string(),
                }),
                ..FileCheckResult::default()
            };
        }
        FileCheckResult {
            diagnostics: build(src),
            ..FileCheckResult::default()
        }
    }

    fn synthetic_diag(
        path: &Path,
        line: usize,
        range: ruff_text_size::TextRange,
        replacement: &str,
    ) -> Diagnostic {
        use ruff_diagnostics::{Edit, Fix};
        use ruff_source_file::OneIndexed;
        let rule = &crate::rules::arch::reindex_is_default::RULE;
        let edit = if replacement.is_empty() {
            Edit::range_deletion(range)
        } else {
            Edit::range_replacement(replacement.to_string(), range)
        };
        Diagnostic {
            rule,
            severity: rule.severity,
            path: path.to_path_buf(),
            range,
            location: LineColumn {
                line: OneIndexed::new(line).expect("non-zero"),
                column: OneIndexed::MIN,
            },
            message: "synthetic".to_string(),
            fix: Some(Fix::safe_edit(edit)),
        }
    }

    #[test]
    fn fix_loop_isolates_invalid_fix_and_preserves_valid_fixes_in_same_pass() {
        use ruff_text_size::{TextRange, TextSize};

        let path = Path::new("partial.py");
        let initial = "a = 1\nb = 2\nc = 3\n".to_string();
        let rule = &crate::rules::arch::reindex_is_default::RULE;

        let (final_src, res) = run_fix_loop(initial, path, false, |src| {
            synthetic_check(src, path, |src| {
                let mut diags = Vec::new();
                if let Some(pos) = src.find("a = 1\n") {
                    let s = TextSize::try_from(pos).expect("offset");
                    diags.push(synthetic_diag(
                        path,
                        1,
                        TextRange::new(s, s + TextSize::from(5)),
                        "a = 10",
                    ));
                }
                if let Some(pos) = src.find("b = 2\n") {
                    let s = TextSize::try_from(pos).expect("offset");
                    diags.push(synthetic_diag(
                        path,
                        2,
                        TextRange::new(s, s + TextSize::from(5)),
                        "b = (invalid syntax",
                    ));
                }
                if let Some(pos) = src.find("c = 3\n") {
                    let s = TextSize::try_from(pos).expect("offset");
                    diags.push(synthetic_diag(
                        path,
                        3,
                        TextRange::new(s, s + TextSize::from(5)),
                        "c = 30",
                    ));
                }
                diags
            })
        });

        assert!(res.syntax_error.is_none());
        assert_eq!(final_src, "a = 10\nb = 2\nc = 30\n");
        assert_eq!(res.fixes_applied, 2);
        assert_eq!(res.diagnostics.len(), 1);
        assert_eq!(res.diagnostics[0].location.line.get(), 2);
        assert_eq!(res.fix_warnings.len(), 1);
        assert_eq!(res.fix_warnings[0].path, path);
        assert_eq!(res.fix_warnings[0].rule, Some(rule.id));
        assert_eq!(res.fix_warnings[0].line, Some(2));
        assert!(res.fix_warnings[0].message.contains("invalid Python"));
    }

    #[test]
    fn fix_loop_records_warning_when_sole_fix_produces_invalid_syntax() {
        use ruff_text_size::{TextRange, TextSize};

        let path = Path::new("sole_bad.py");
        let initial = "x = 1\n".to_string();
        let rule = &crate::rules::arch::reindex_is_default::RULE;

        let (final_src, res) = run_fix_loop(initial.clone(), path, false, |src| {
            synthetic_check(src, path, |_| {
                vec![synthetic_diag(
                    path,
                    1,
                    TextRange::new(TextSize::from(0), TextSize::from(5)),
                    "def broken(:",
                )]
            })
        });

        assert_eq!(final_src, initial);
        assert_eq!(res.fixes_applied, 0);
        assert!(res.syntax_error.is_none());
        assert_eq!(res.fix_warnings.len(), 1);
        assert_eq!(res.fix_warnings[0].rule, Some(rule.id));
        assert_eq!(res.fix_warnings[0].line, Some(1));
    }

    #[test]
    fn fix_loop_retains_warning_when_later_pass_clears_offending_diagnostic() {
        use ruff_text_size::{TextRange, TextSize};

        let path = Path::new("retain.py");
        let initial = "a = 1\nb = 2\n".to_string();

        let (final_src, res) = run_fix_loop(initial, path, false, |src| {
            synthetic_check(src, path, |src| {
                if let Some(pos) = src.find("a = 1\n") {
                    let a = TextSize::try_from(pos).expect("offset");
                    let b = TextSize::try_from(src.find("b = 2\n").expect("b")).expect("offset");
                    vec![
                        synthetic_diag(path, 1, TextRange::new(a, a + TextSize::from(5)), "a = 10"),
                        synthetic_diag(
                            path,
                            2,
                            TextRange::new(b, b + TextSize::from(5)),
                            "b = (broken",
                        ),
                    ]
                } else {
                    Vec::new()
                }
            })
        });

        assert_eq!(final_src, "a = 10\nb = 2\n");
        assert_eq!(res.fixes_applied, 1);
        assert_eq!(res.fix_warnings.len(), 1);
        assert_eq!(res.fix_warnings[0].line, Some(2));
    }

    #[test]
    fn fix_loop_preserves_multiple_same_rule_warnings_and_clears_resolved_ones() {
        use ruff_text_size::{TextRange, TextSize};

        // Two broken fixes from the same rule with identical parse errors: `a = 1` disappears
        // after `b = 2` is fixed while `c = 3` is retried and fails again. Both warnings must
        // survive with accurate lines.
        let path = Path::new("multi_bad.py");
        let initial = "a = 1\nb = 2\nc = 3\n".to_string();
        let (final_src, res) = run_fix_loop(initial, path, false, |src| {
            synthetic_check(src, path, |src| {
                let mut diags = Vec::new();
                if src.contains("b = 2\n")
                    && let Some(pos) = src.find("a = 1\n")
                {
                    let s = TextSize::try_from(pos).expect("offset");
                    diags.push(synthetic_diag(
                        path,
                        1,
                        TextRange::new(s, s + TextSize::from(5)),
                        "def broken(:",
                    ));
                }
                if let Some(pos) = src.find("b = 2\n") {
                    let s = TextSize::try_from(pos).expect("offset");
                    diags.push(synthetic_diag(
                        path,
                        2,
                        TextRange::new(s, s + TextSize::from(5)),
                        "b = 20",
                    ));
                }
                if let Some(pos) = src.find("c = 3\n") {
                    let s = TextSize::try_from(pos).expect("offset");
                    diags.push(synthetic_diag(
                        path,
                        3,
                        TextRange::new(s, s + TextSize::from(5)),
                        "def broken(:",
                    ));
                }
                diags
            })
        });
        assert_eq!(final_src, "a = 1\nb = 20\nc = 3\n");
        assert_eq!(res.fixes_applied, 1);
        let warning_lines: Vec<Option<usize>> = res.fix_warnings.iter().map(|w| w.line).collect();
        assert_eq!(warning_lines, vec![Some(1), Some(3)]);

        // Two deletions valid individually (with `pass` on second pass) but invalid together on
        // pass 1: pass 1 applies the first and skips the second; pass 2 replaces the second with
        // `pass`, clearing the stale warning.
        let path2 = Path::new("empty_block.py");
        let initial2 = "if cond:\n    a = 1\n    b = 2\n".to_string();
        let (final_src2, res2) = run_fix_loop(initial2, path2, false, |src| {
            synthetic_check(src, path2, |src| {
                let mut diags = Vec::new();
                let has_a = src.find("    a = 1\n");
                let has_b = src.find("    b = 2\n");
                if let Some(pos) = has_a {
                    let s = TextSize::try_from(pos).expect("offset");
                    diags.push(synthetic_diag(
                        path2,
                        2,
                        TextRange::new(s, s + TextSize::from(10)),
                        "",
                    ));
                }
                if let Some(pos) = has_b {
                    let s = TextSize::try_from(pos).expect("offset");
                    // On pass 1 (when `a = 1` still exists), deleting `b = 2` together with
                    // `a = 1` empties the `if` block; on pass 2 (sole remaining stmt), it writes
                    // `pass` cleanly.
                    let repl = if has_a.is_some() { "" } else { "    pass\n" };
                    diags.push(synthetic_diag(
                        path2,
                        3,
                        TextRange::new(s, s + TextSize::from(10)),
                        repl,
                    ));
                }
                diags
            })
        });
        assert_eq!(final_src2, "if cond:\n    pass\n");
        assert_eq!(res2.fixes_applied, 2);
        assert!(res2.diagnostics.is_empty());
        assert_eq!(res2.fix_warnings, Vec::new());
    }
}
