use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use aho_corasick::AhoCorasick;
use ignore::WalkBuilder;
use ignore::types::TypesBuilder;
use rayon::prelude::*;
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Expr, ModModule, Stmt};
use ruff_python_parser::lexer::lex;
use ruff_python_parser::{Mode, parse_parenthesized_expression_range};
use ruff_text_size::TextRange;
use rustc_hash::{FxHashMap, FxHashSet};
use unicode_normalization::UnicodeNormalization;

use crate::config::{Config, ReferencesConfig, resolve_existing_or_lexical};

type SourceFingerprint = (usize, u64, u64);

fn source_fingerprint(source: &str) -> SourceFingerprint {
    let mut h1 = DefaultHasher::new();
    0u8.hash(&mut h1);
    source.hash(&mut h1);
    let mut h2 = DefaultHasher::new();
    1u8.hash(&mut h2);
    source.hash(&mut h2);
    (source.len(), h1.finish(), h2.finish())
}

#[derive(Debug, Clone)]
pub(crate) struct FileReferenceContribution {
    pub(crate) flags: ReferenceExtractFlags,
    source_fingerprint: Option<SourceFingerprint>,
    words: Vec<String>,
}

impl FileReferenceContribution {
    #[must_use]
    pub(crate) fn matches_source(&self, source: &str) -> bool {
        self.source_fingerprint == Some(source_fingerprint(source))
    }
}

/// Project-wide reference words and allowlists collected from `[tool.xpx.references]`.
#[derive(Debug, Default, Clone)]
pub struct CollectedReferences {
    word_ref_counts: FxHashMap<String, usize>,
    long_word_matcher: Option<AhoCorasick>,
    allowed_names: FxHashSet<String>,
    allowed_single_words: FxHashSet<String>,
    file_contributions: FxHashMap<PathBuf, FileReferenceContribution>,
}

impl CollectedReferences {
    fn from_components(
        word_ref_counts: FxHashMap<String, usize>,
        allowed_names: FxHashSet<String>,
        allowed_single_words: FxHashSet<String>,
        file_contributions: FxHashMap<PathBuf, FileReferenceContribution>,
    ) -> Self {
        let mut long_words: Vec<&str> = word_ref_counts
            .keys()
            .map(String::as_str)
            .filter(|w| char_len(w) >= 6)
            .collect();
        long_words.sort_unstable();
        let long_word_matcher = if long_words.is_empty() {
            None
        } else {
            AhoCorasick::new(&long_words).ok()
        };
        Self {
            word_ref_counts,
            long_word_matcher,
            allowed_names,
            allowed_single_words,
            file_contributions,
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.word_ref_counts.is_empty()
    }

    #[must_use]
    pub(crate) fn file_contribution(
        &self,
        canon_path: &Path,
    ) -> Option<&FileReferenceContribution> {
        self.file_contributions.get(canon_path)
    }

    fn is_permitted_word(&self, word: &str) -> bool {
        !word.is_empty()
            && !self.allowed_names.contains(word)
            && !self.allowed_single_words.contains(word)
    }

    /// Return a new [`CollectedReferences`] replacing an existing corpus file's contribution with
    /// words extracted from its modified in-memory `module` (removing words contributed solely by
    /// the on-disk version and adding new words). Returns `None` when the effective word set is
    /// unchanged, avoiding cloning.
    pub(crate) fn with_replaced_file_module(
        &self,
        contrib: &FileReferenceContribution,
        module: &ModModule,
    ) -> Option<Self> {
        let mut new_words: FxHashSet<String> = FxHashSet::default();
        collect_from_parsed_module(module, contrib.flags, &mut |word| {
            if self.is_permitted_word(&word) {
                new_words.insert(word);
            }
        });

        let removed: Vec<&str> = contrib
            .words
            .iter()
            .map(String::as_str)
            .filter(|w| !new_words.contains(*w) && self.word_ref_counts.get(*w) == Some(&1))
            .collect();
        let added: Vec<String> = new_words
            .into_iter()
            .filter(|w| !self.word_ref_counts.contains_key(w))
            .collect();

        if removed.is_empty() && added.is_empty() {
            return None;
        }

        let mut updated = self.word_ref_counts.clone();
        for word in removed {
            updated.remove(word);
        }
        for word in added {
            updated.insert(word, 1);
        }
        Some(Self::from_components(
            updated,
            self.allowed_names.clone(),
            FxHashSet::default(),
            FxHashMap::default(),
        ))
    }

    /// Return a new [`CollectedReferences`] merging additional extracted words from an already-parsed
    /// virtual in-memory module without mutating the shared on-disk cache. Returns `None` when all
    /// extracted words are already present, avoiding cloning.
    pub(crate) fn merged_with_virtual_module(
        &self,
        module: &ModModule,
        flags: ReferenceExtractFlags,
    ) -> Option<Self> {
        let mut added: Vec<String> = Vec::new();
        collect_from_parsed_module(module, flags, &mut |word| {
            if self.is_permitted_word(&word) && !self.word_ref_counts.contains_key(&word) {
                added.push(word);
            }
        });
        if added.is_empty() {
            return None;
        }
        let mut updated = self.word_ref_counts.clone();
        for word in added {
            updated.insert(word, 1);
        }
        Some(Self::from_components(
            updated,
            self.allowed_names.clone(),
            FxHashSet::default(),
            FxHashMap::default(),
        ))
    }

    #[must_use]
    pub fn matches_name(&self, raw: &str) -> bool {
        if self.word_ref_counts.is_empty() || raw.is_empty() {
            return false;
        }
        let nfc = to_nfc(raw);
        let lower_exact = nfc.to_lowercase();
        if self.allowed_names.contains(&lower_exact) {
            return false;
        }

        let (words, raw_chunks) = split_identifier_words(&nfc);
        if words.is_empty() {
            return false;
        }
        if words
            .iter()
            .any(|word| self.word_ref_counts.contains_key(word))
            || raw_chunks
                .iter()
                .any(|chunk| self.word_ref_counts.contains_key(chunk))
        {
            return true;
        }
        let Some(matcher) = &self.long_word_matcher else {
            return false;
        };
        matches_joined_words(matcher, &words)
    }
}

fn matches_joined_words(matcher: &AhoCorasick, words: &[String]) -> bool {
    if words.len() < 2 {
        return false;
    }
    let total_len: usize = words.iter().map(String::len).sum();
    let mut joined = String::with_capacity(total_len);
    let mut word_idx_at = vec![None; total_len + 1];
    for (idx, word) in words.iter().enumerate() {
        word_idx_at[joined.len()] = Some(idx);
        joined.push_str(word);
    }
    word_idx_at[joined.len()] = Some(words.len());

    matcher.find_overlapping_iter(&joined).any(|m| {
        matches!(
            (word_idx_at[m.start()], word_idx_at[m.end()]),
            (Some(start_idx), Some(end_idx)) if end_idx >= start_idx + 2
        )
    })
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum CollectionMode {
    Serial,
    Parallel,
}

#[inline]
fn char_len(s: &str) -> usize {
    if s.is_ascii() {
        s.len()
    } else {
        s.chars().count()
    }
}

#[inline]
fn to_nfc(s: &str) -> Cow<'_, str> {
    if s.is_ascii() {
        Cow::Borrowed(s)
    } else {
        Cow::Owned(s.nfc().collect())
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct ReferenceExtractFlags {
    pub acronyms: bool,
    pub surnames: bool,
}

pub(crate) fn canonical_or_lexical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| resolve_existing_or_lexical(path))
}

pub(crate) fn reference_python_files_map(
    project_root: &Path,
    references: &ReferencesConfig,
    config: &Config,
) -> BTreeMap<PathBuf, ReferenceExtractFlags> {
    // Merge flags by resolved lexical root so identical roots (e.g. `title-acronym-paths = ["src"]`
    // and `surname-reference-paths = ["src"]`) are walked once while symlink aliases keep their
    // own path-based exclusions; collected files are deduplicated by canonical path below.
    let mut roots: BTreeMap<PathBuf, ReferenceExtractFlags> = BTreeMap::new();
    for path in &references.title_acronym_paths {
        let resolved = resolve_reference_entry_path(project_root, path);
        roots.entry(resolved).or_default().acronyms = true;
    }
    for path in &references.surname_reference_paths {
        let resolved = resolve_reference_entry_path(project_root, path);
        roots.entry(resolved).or_default().surnames = true;
    }

    let mut files: BTreeMap<PathBuf, ReferenceExtractFlags> = BTreeMap::new();
    for (walk_root, flags) in roots {
        for file in collect_reference_python_files(&walk_root, config) {
            let entry = files.entry(file).or_default();
            entry.acronyms |= flags.acronyms;
            entry.surnames |= flags.surnames;
        }
    }
    files
}

fn build_allowed_single_words(references: &ReferencesConfig) -> FxHashSet<String> {
    // Only single-token allowed names (without separators like `_` or `-`) exempt derived source
    // words; e.g. `allowed-names = ["box_cox"]` exempts the exact identifier `box_cox` without
    // globally disabling `banned-words = ["boxcox"]`.
    references
        .allowed_names
        .iter()
        .map(|name| to_nfc(name.trim()))
        .filter(|name| !name.is_empty() && name.chars().all(char::is_alphanumeric))
        .map(|name| normalize_identifier_word(&name))
        .filter(|name| !name.is_empty())
        .collect()
}

/// Collect project-wide reference words from disk, reusing any already-read file sources in
/// `pre_read` (keyed by canonical/lexical path) to avoid redundant disk reads.
pub(crate) fn collect_references_with_sources(
    project_root: &Path,
    references: &ReferencesConfig,
    config: &Config,
    pre_read: &FxHashMap<PathBuf, &str>,
) -> CollectedReferences {
    let files_map = (!references.title_acronym_paths.is_empty()
        || !references.surname_reference_paths.is_empty())
    .then(|| reference_python_files_map(project_root, references, config));
    collect_references_with_sources_map(
        project_root,
        references,
        files_map.as_ref(),
        pre_read,
        CollectionMode::Serial,
    )
}

pub(crate) fn collect_references_with_sources_map(
    project_root: &Path,
    references: &ReferencesConfig,
    files_map: Option<&BTreeMap<PathBuf, ReferenceExtractFlags>>,
    pre_read: &FxHashMap<PathBuf, &str>,
    mode: CollectionMode,
) -> CollectedReferences {
    if references.banned_words.is_empty()
        && references.surname_directory.is_none()
        && references.title_acronym_paths.is_empty()
        && references.surname_reference_paths.is_empty()
    {
        return CollectedReferences::default();
    }

    let allowed_names: FxHashSet<String> = references
        .allowed_names
        .iter()
        .map(|name| to_nfc(name.trim()).to_lowercase())
        .filter(|name| !name.is_empty())
        .collect();
    let allowed_single_words = build_allowed_single_words(references);

    let mut base_words: FxHashSet<String> = FxHashSet::default();
    let mut insert_base = |word: String| {
        if !word.is_empty()
            && !allowed_names.contains(&word)
            && !allowed_single_words.contains(&word)
        {
            base_words.insert(word);
        }
    };

    for raw in &references.banned_words {
        insert_base(normalize_banned_word(raw));
    }

    if let Some(dir) = &references.surname_directory {
        let resolved_dir = resolve_reference_entry_path(project_root, dir);
        collect_surnames_from_directory(&resolved_dir, &mut insert_base);
    }

    let mut word_ref_counts: FxHashMap<String, usize> =
        base_words.into_iter().map(|word| (word, 1)).collect();
    let mut file_contributions: FxHashMap<PathBuf, FileReferenceContribution> =
        FxHashMap::default();

    if let Some(base_files) = files_map {
        let entries: Vec<(&PathBuf, ReferenceExtractFlags)> =
            base_files.iter().map(|(f, &fl)| (f, fl)).collect();
        let run_parallel = matches!(mode, CollectionMode::Parallel)
            && entries.len() > 1
            && rayon::current_thread_index().is_none();
        let collected: Vec<(
            &PathBuf,
            ReferenceExtractFlags,
            Option<SourceFingerprint>,
            Vec<String>,
        )> = if run_parallel {
            entries
                .par_iter()
                .map(|&(file, flags)| {
                    let (fp, words) = collect_file_words(file, flags, pre_read);
                    (file, flags, fp, words)
                })
                .collect()
        } else {
            entries
                .iter()
                .map(|&(file, flags)| {
                    let (fp, words) = collect_file_words(file, flags, pre_read);
                    (file, flags, fp, words)
                })
                .collect()
        };

        for (file, flags, fp, raw_words) in collected {
            let mut file_words: FxHashSet<String> = FxHashSet::default();
            for word in raw_words {
                if !word.is_empty()
                    && !allowed_names.contains(&word)
                    && !allowed_single_words.contains(&word)
                {
                    file_words.insert(word);
                }
            }
            let mut words: Vec<String> = file_words.into_iter().collect();
            words.sort_unstable();
            for word in &words {
                if let Some(count) = word_ref_counts.get_mut(word.as_str()) {
                    *count += 1;
                } else {
                    word_ref_counts.insert(word.clone(), 1);
                }
            }
            file_contributions.insert(
                file.clone(),
                FileReferenceContribution {
                    flags,
                    source_fingerprint: fp,
                    words,
                },
            );
        }
    }

    CollectedReferences::from_components(
        word_ref_counts,
        allowed_names,
        allowed_single_words,
        file_contributions,
    )
}

pub(crate) fn normalize_banned_word(raw: &str) -> String {
    normalize_identifier_word(&to_nfc(raw.trim()))
}

fn resolve_reference_entry_path(project_root: &Path, entry: &Path) -> PathBuf {
    let joined = if entry.is_absolute() || project_root.as_os_str().is_empty() {
        entry.to_path_buf()
    } else {
        project_root.join(entry)
    };
    let resolved = resolve_existing_or_lexical(&joined);
    if resolved.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        resolved
    }
}

fn collect_reference_python_files(root: &Path, config: &Config) -> Vec<PathBuf> {
    if !root.exists() {
        return Vec::new();
    }
    if root.is_file() {
        return vec![canonical_or_lexical(root)];
    }

    let mut types = TypesBuilder::new();
    types.add_defaults();
    types.select("py");
    let Ok(matcher) = types.build() else {
        return Vec::new();
    };

    let walk_config = config.clone();
    let walk_root = root.to_path_buf();
    let mut builder = WalkBuilder::new(root);
    builder.types(matcher);
    builder.filter_entry(move |entry| {
        entry.depth() == 0
            || !walk_config.is_excluded_entry(
                entry.path(),
                &walk_root,
                entry.file_type().is_some_and(|ft| ft.is_dir()),
            )
    });

    let mut out = Vec::new();
    for entry in builder.build().flatten() {
        if entry.file_type().is_some_and(|ft| ft.is_file()) {
            out.push(canonical_or_lexical(entry.path()));
        }
    }
    out.sort();
    out.dedup();
    out
}

fn collect_surnames_from_directory(dir: &Path, insert: &mut impl FnMut(String)) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let is_dir = entry.file_type().is_ok_and(|ft| ft.is_dir()) || entry.path().is_dir();
        if is_dir && let Some(name) = entry.file_name().to_str() {
            names.push(name.to_owned());
        }
    }
    names.sort();
    for name in names {
        if let Some(surname) = extract_surname_from_dir_name(&name) {
            insert(surname);
        }
    }
}

fn extract_surname_from_dir_name(raw_name: &str) -> Option<String> {
    let name = to_nfc(raw_name);
    let mut letter_end = 0usize;
    let mut letter_count = 0usize;
    for (idx, ch) in name.char_indices() {
        if ch.is_alphabetic() && ch.is_lowercase() {
            letter_count += 1;
            letter_end = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    if letter_count < 4 {
        return None;
    }
    let bytes = &name.as_bytes()[letter_end..];
    if bytes.len() < 4 || !bytes[..4].iter().all(u8::is_ascii_digit) {
        return None;
    }
    if bytes.get(4).is_some_and(u8::is_ascii_digit) {
        return None;
    }
    let folded = fold_ascii_letters(&name[..letter_end]);
    (folded.len() >= 4).then_some(folded)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DocstringScanState {
    ExpectDocstring,
    AwaitSuiteColon,
    AfterSuiteColon,
    AwaitIndent,
    Normal,
}

fn update_paren_depth(kind: TokenKind, paren_depth: &mut u32) {
    match kind {
        TokenKind::Lpar | TokenKind::Lsqb | TokenKind::Lbrace => {
            *paren_depth = paren_depth.saturating_add(1);
        }
        TokenKind::Rpar | TokenKind::Rsqb | TokenKind::Rbrace => {
            *paren_depth = paren_depth.saturating_sub(1);
        }
        _ => {}
    }
}

fn next_significant_token(
    lexer: &mut ruff_python_parser::lexer::Lexer<'_>,
) -> (TokenKind, ruff_text_size::TextRange) {
    loop {
        let kind = lexer.next_token();
        if !matches!(kind, TokenKind::Comment | TokenKind::NonLogicalNewline) {
            return (kind, lexer.current_range());
        }
    }
}

/// Consume a candidate docstring starting at `first_kind` (`TokenKind::String` or `TokenKind::Lpar`)
/// and return the lookahead token following the candidate so the caller's state machine never skips
/// a subsequent `def` / `class` token.
fn consume_docstring_candidate(
    source: &str,
    lexer: &mut ruff_python_parser::lexer::Lexer<'_>,
    first_kind: TokenKind,
    first_range: TextRange,
    paren_depth: &mut u32,
    docstrings: &mut Vec<String>,
) -> (TokenKind, TextRange) {
    let mut open_parens = 0u32;
    let (mut kind, mut range) = (first_kind, first_range);

    while kind == TokenKind::Lpar {
        open_parens = open_parens.saturating_add(1);
        *paren_depth = paren_depth.saturating_add(1);
        (kind, range) = next_significant_token(lexer);
    }
    if kind != TokenKind::String {
        return (kind, range);
    }

    // Track only the inner string token run (excluding outer parentheses) so
    // `parse_parenthesized_expression_range` decodes even deeply parenthesized docstrings in O(1)
    // stack space without recursing on outer `(` tokens.
    let strings_start = range.start();
    let mut strings_end = range.end();
    loop {
        (kind, range) = next_significant_token(lexer);
        if kind == TokenKind::String {
            strings_end = range.end();
        } else {
            break;
        }
    }

    while open_parens > 0 && kind == TokenKind::Rpar {
        open_parens -= 1;
        *paren_depth = paren_depth.saturating_sub(1);
        (kind, range) = next_significant_token(lexer);
    }

    if open_parens == 0
        && matches!(
            kind,
            TokenKind::Newline | TokenKind::Semi | TokenKind::Dedent | TokenKind::EndOfFile
        )
        && let Ok(parsed) =
            parse_parenthesized_expression_range(source, TextRange::new(strings_start, strings_end))
        && let Expr::StringLiteral(lit) = *parsed.into_syntax().body
    {
        docstrings.push(lit.value.to_str().to_owned());
    }
    (kind, range)
}

/// Extract module, class, and function docstrings using Ruff's streaming lexer (O(1) stack space,
/// zero full-file AST allocation, exact Python string concatenation and escape decoding).
fn collect_docstrings_from_source(source: &str) -> Vec<String> {
    if source.len() > u32::MAX as usize || !source.contains(['"', '\'']) {
        return Vec::new();
    }
    let mut docstrings = Vec::new();
    let mut lexer = lex(source, Mode::Module);
    let mut state = DocstringScanState::ExpectDocstring;
    let mut paren_depth = 0u32;
    let mut pending_lambdas = 0u32;
    let mut pending: Option<(TokenKind, TextRange)> = None;

    loop {
        let (kind, range) = pending
            .take()
            .unwrap_or_else(|| next_significant_token(&mut lexer));
        if kind == TokenKind::EndOfFile {
            break;
        }

        match state {
            DocstringScanState::ExpectDocstring => {
                if matches!(kind, TokenKind::String | TokenKind::Lpar) {
                    let next = consume_docstring_candidate(
                        source,
                        &mut lexer,
                        kind,
                        range,
                        &mut paren_depth,
                        &mut docstrings,
                    );
                    state = DocstringScanState::Normal;
                    pending = Some(next);
                } else {
                    state = DocstringScanState::Normal;
                    pending = Some((kind, range));
                }
            }
            DocstringScanState::AfterSuiteColon => {
                if kind == TokenKind::Newline {
                    state = DocstringScanState::AwaitIndent;
                } else if matches!(kind, TokenKind::String | TokenKind::Lpar) {
                    let next = consume_docstring_candidate(
                        source,
                        &mut lexer,
                        kind,
                        range,
                        &mut paren_depth,
                        &mut docstrings,
                    );
                    state = DocstringScanState::Normal;
                    pending = Some(next);
                } else {
                    state = DocstringScanState::Normal;
                    pending = Some((kind, range));
                }
            }
            DocstringScanState::AwaitIndent => {
                if kind == TokenKind::Indent {
                    state = DocstringScanState::ExpectDocstring;
                } else {
                    state = DocstringScanState::Normal;
                    pending = Some((kind, range));
                }
            }
            DocstringScanState::AwaitSuiteColon => {
                update_paren_depth(kind, &mut paren_depth);
                if paren_depth == 0 {
                    if kind == TokenKind::Lambda {
                        pending_lambdas = pending_lambdas.saturating_add(1);
                    } else if kind == TokenKind::Colon {
                        if pending_lambdas > 0 {
                            pending_lambdas -= 1;
                        } else {
                            state = DocstringScanState::AfterSuiteColon;
                        }
                    } else if matches!(
                        kind,
                        TokenKind::Newline | TokenKind::Semi | TokenKind::Dedent
                    ) {
                        pending_lambdas = 0;
                        state = DocstringScanState::Normal;
                    }
                }
            }
            DocstringScanState::Normal => {
                if paren_depth == 0 && matches!(kind, TokenKind::Def | TokenKind::Class) {
                    pending_lambdas = 0;
                    state = DocstringScanState::AwaitSuiteColon;
                } else {
                    update_paren_depth(kind, &mut paren_depth);
                }
            }
        }
    }

    docstrings
}

fn record_body_docstring<'a>(body: &'a [Stmt], out: &mut Vec<&'a str>) {
    if let Some(Stmt::Expr(expr_stmt)) = body.first()
        && let Expr::StringLiteral(doc) = expr_stmt.value.as_ref()
    {
        out.push(doc.value.to_str());
    }
}

/// Collect docstrings iteratively from an already-parsed module AST (avoiding re-lexing or
/// re-parsing during single-file in-memory checks).
fn collect_docstrings_from_module(module: &ModModule) -> Vec<&str> {
    let mut docstrings = Vec::new();
    record_body_docstring(&module.body, &mut docstrings);
    let mut stack: Vec<&[Stmt]> = vec![&module.body];
    while let Some(suite) = stack.pop() {
        let mut child_suites: Vec<&[Stmt]> = Vec::new();
        for stmt in suite {
            match stmt {
                Stmt::FunctionDef(func) => {
                    record_body_docstring(&func.body, &mut docstrings);
                    child_suites.push(&func.body);
                }
                Stmt::ClassDef(cls) => {
                    record_body_docstring(&cls.body, &mut docstrings);
                    child_suites.push(&cls.body);
                }
                Stmt::If(if_stmt) => {
                    child_suites.push(&if_stmt.body);
                    for clause in &if_stmt.elif_else_clauses {
                        child_suites.push(&clause.body);
                    }
                }
                Stmt::For(for_stmt) => {
                    child_suites.push(&for_stmt.body);
                    child_suites.push(&for_stmt.orelse);
                }
                Stmt::While(while_stmt) => {
                    child_suites.push(&while_stmt.body);
                    child_suites.push(&while_stmt.orelse);
                }
                Stmt::With(with_stmt) => child_suites.push(&with_stmt.body),
                Stmt::Try(try_stmt) => {
                    child_suites.push(&try_stmt.body);
                    for handler in &try_stmt.handlers {
                        let ruff_python_ast::ExceptHandler::ExceptHandler(h) = handler;
                        child_suites.push(&h.body);
                    }
                    child_suites.push(&try_stmt.orelse);
                    child_suites.push(&try_stmt.finalbody);
                }
                Stmt::Match(match_stmt) => {
                    for case in &match_stmt.cases {
                        child_suites.push(&case.body);
                    }
                }
                _ => {}
            }
        }
        for sub in child_suites.into_iter().rev() {
            if !sub.is_empty() {
                stack.push(sub);
            }
        }
    }
    docstrings
}

fn collect_from_parsed_module(
    module: &ModModule,
    flags: ReferenceExtractFlags,
    insert: &mut impl FnMut(String),
) {
    for doc in collect_docstrings_from_module(module) {
        collect_from_docstring(doc, flags, insert);
    }
}

fn collect_from_docstring(
    doc: &str,
    flags: ReferenceExtractFlags,
    insert: &mut impl FnMut(String),
) {
    for section in extract_references_sections(doc) {
        let entries = split_reference_entries(&section);
        if flags.acronyms {
            for entry in &entries {
                extract_title_acronyms(entry, insert);
            }
        }
        if flags.surnames {
            for entry in &entries {
                if let Some(surname) = parse_first_author_surname(entry) {
                    insert(surname);
                }
            }
        }
    }
}

fn collect_file_words(
    path: &Path,
    flags: ReferenceExtractFlags,
    pre_read: &FxHashMap<PathBuf, &str>,
) -> (Option<SourceFingerprint>, Vec<String>) {
    let mut words = Vec::new();
    if let Some(&src) = pre_read.get(path) {
        collect_from_python_source(src, flags, &mut |w| words.push(w));
        return (Some(source_fingerprint(src)), words);
    }
    let Ok(meta) = fs::metadata(path) else {
        return (None, words);
    };
    if meta.len() > u64::from(u32::MAX) {
        return (None, words);
    }
    let Ok(source) = fs::read_to_string(path) else {
        return (None, words);
    };
    collect_from_python_source(&source, flags, &mut |w| words.push(w));
    (Some(source_fingerprint(&source)), words)
}

pub(crate) fn collect_from_python_source(
    source: &str,
    flags: ReferenceExtractFlags,
    insert: &mut impl FnMut(String),
) {
    for doc in collect_docstrings_from_source(source) {
        collect_from_docstring(&doc, flags, insert);
    }
}

fn is_section_underline(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.len() >= 3 && (trimmed.bytes().all(|b| b == b'-') || trimmed.bytes().all(|b| b == b'='))
}

fn extract_references_sections(docstring: &str) -> Vec<Vec<&str>> {
    let lines: Vec<&str> = docstring.lines().collect();
    let mut sections = Vec::new();
    let mut i = 0usize;
    while i + 1 < lines.len() {
        if lines[i].trim() == "References" && is_section_underline(lines[i + 1]) {
            i += 2;
            let start = i;
            while i < lines.len() {
                if !lines[i].trim().is_empty()
                    && lines
                        .get(i + 1)
                        .is_some_and(|next| is_section_underline(next))
                {
                    break;
                }
                i += 1;
            }
            sections.push(lines[start..i].to_vec());
        } else {
            i += 1;
        }
    }
    sections
}

#[derive(Debug)]
struct ReferenceEntry {
    marked: bool,
    text: String,
}

fn split_reference_entries(lines: &[&str]) -> Vec<ReferenceEntry> {
    let mut non_empty = lines.iter().copied().filter(|line| !line.trim().is_empty());
    let Some(first) = non_empty.next() else {
        return Vec::new();
    };
    let second = non_empty.next();

    let base_indent = lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| leading_indent(line))
        .min()
        .unwrap_or(0);

    if let Some(max_marker_indent) = detect_marked_indent(lines, first, second, base_indent) {
        split_marked_entries(lines, max_marker_indent.max(base_indent))
    } else {
        split_unmarked_entries(lines, base_indent)
    }
}

fn looks_like_reference_entry(trimmed: &str, marked: bool) -> bool {
    let entry = ReferenceEntry {
        marked,
        text: trimmed.to_owned(),
    };
    if parse_first_author_surname(&entry).is_some() {
        return true;
    }
    let mut found_acronym = false;
    extract_title_acronyms(&entry, &mut |_| found_acronym = true);
    found_acronym
}

/// Determine whether a `References` section uses marked entries and return the maximum indentation
/// at which markers appear:
/// 1. First non-empty line starts with a marker (handles right-aligned lists like ` 8.`/`10.`).
/// 2. Any line starts with an unambiguous RST citation marker (`.. [1]`), even when indented after
///    multi-line, quoted, or dated introductory prose.
/// 3. Second non-empty line starts with a marker after a plain intro line (no quote, year, or
///    unmarked reference content).
/// 4. Consistent indented numbered/bracketed lists (`>= 2` items at one indent `> base_indent`
///    containing at least one reference entry) after dated or multi-line introductory prose.
/// 5. Base-indent markers judged by comparing unmarked vs. marked reference block counts in
///    `detect_base_indent_marker`.
fn detect_marked_indent(
    lines: &[&str],
    first: &str,
    second: Option<&str>,
    base_indent: usize,
) -> Option<usize> {
    let first_trimmed = first.trim();
    if starts_with_ref_marker(first_trimmed) {
        return Some(leading_indent(first));
    }
    if let Some(max_rst_indent) = lines
        .iter()
        .filter(|line| strip_rst_citation_marker(line.trim()).is_some())
        .map(|line| leading_indent(line))
        .max()
    {
        return Some(max_rst_indent);
    }
    if let Some(second_line) = second
        && starts_with_ref_marker(second_line.trim())
        && !first_trimmed.contains(['"', '\u{201C}'])
        && !contains_bibliography_year(first_trimmed)
        && !looks_like_reference_entry(first_trimmed, false)
    {
        return Some(leading_indent(second_line));
    }
    if let Some(indented_list) = detect_indented_citation_list(lines, base_indent) {
        return Some(indented_list);
    }
    detect_base_indent_marker(lines, base_indent)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ListAlign {
    Left(usize),
    Right(usize),
}

#[derive(Debug, Default)]
struct IndentedListGroup {
    marker_count: usize,
    ref_count: usize,
    min_indent: usize,
    max_indent: usize,
}

#[derive(Debug)]
struct ActiveIndentedItem {
    group: ListAlign,
    item_indent: usize,
    buf: String,
}

fn flush_active_indented_item(
    slot: &mut Option<ActiveIndentedItem>,
    groups: &mut BTreeMap<ListAlign, IndentedListGroup>,
) {
    if let Some(item) = slot.take()
        && !item.buf.is_empty()
        && looks_like_reference_entry(&item.buf, true)
        && let Some(group) = groups.get_mut(&item.group)
    {
        group.ref_count += 1;
    }
}

fn count_unmarked_ref_blocks(lines: &[&str], base_indent: usize) -> usize {
    let mut count = 0usize;
    let mut current = String::new();
    let flush = |buf: &mut String, count: &mut usize| {
        if !buf.is_empty() {
            if looks_like_reference_entry(buf, false) {
                *count += 1;
            }
            buf.clear();
        }
    };
    for &line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush(&mut current, &mut count);
            continue;
        }
        if leading_indent(line) == base_indent {
            flush(&mut current, &mut count);
            current.push_str(trimmed);
        } else if !current.is_empty() {
            current.push(' ');
            current.push_str(trimmed);
        }
    }
    flush(&mut current, &mut count);
    count
}

fn detect_indented_citation_list(lines: &[&str], base_indent: usize) -> Option<usize> {
    // Pass 1 (O(N)): count candidate indented numbered/bracketed marker lines grouped both by
    // left indent and (for right-aligned numbers/brackets like ` 9.`/`10.`) by marker end column.
    let mut groups: BTreeMap<ListAlign, IndentedListGroup> = BTreeMap::new();
    for &line in lines {
        let trimmed = line.trim();
        let indent = leading_indent(line);
        if indent > base_indent
            && let Some((marker_len, _)) = strip_indented_list_marker(trimmed)
        {
            for key in [
                ListAlign::Left(indent),
                ListAlign::Right(indent + marker_len),
            ] {
                let entry = groups.entry(key).or_insert(IndentedListGroup {
                    marker_count: 0,
                    ref_count: 0,
                    min_indent: indent,
                    max_indent: indent,
                });
                entry.marker_count += 1;
                entry.min_indent = entry.min_indent.min(indent);
                entry.max_indent = entry.max_indent.max(indent);
            }
        }
    }

    groups.retain(|key, g| match key {
        ListAlign::Left(_) => g.marker_count >= 2,
        ListAlign::Right(_) => g.marker_count >= 2 && g.max_indent > g.min_indent,
    });
    if groups.is_empty() {
        return None;
    }

    let unmarked_ref_count = count_unmarked_ref_blocks(lines, base_indent);

    // Pass 2 (O(N)): accumulate each qualifying group's marked reference entries. Because any
    // inner marker or `indent <= item_indent` line closes the active item, at most one `Left` and
    // one `Right` item are open at any line.
    let mut active_left: Option<ActiveIndentedItem> = None;
    let mut active_right: Option<ActiveIndentedItem> = None;

    for &line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush_active_indented_item(&mut active_left, &mut groups);
            flush_active_indented_item(&mut active_right, &mut groups);
            continue;
        }
        let indent = leading_indent(line);
        if indent > base_indent
            && let Some((marker_len, body)) = strip_indented_list_marker(trimmed)
        {
            flush_active_indented_item(&mut active_left, &mut groups);
            flush_active_indented_item(&mut active_right, &mut groups);
            let left_key = ListAlign::Left(indent);
            if groups.contains_key(&left_key) {
                active_left = Some(ActiveIndentedItem {
                    group: left_key,
                    item_indent: indent,
                    buf: body.to_owned(),
                });
            }
            let right_key = ListAlign::Right(indent + marker_len);
            if groups.contains_key(&right_key) {
                active_right = Some(ActiveIndentedItem {
                    group: right_key,
                    item_indent: indent,
                    buf: body.to_owned(),
                });
            }
            continue;
        }
        for slot in [&mut active_left, &mut active_right] {
            if let Some(item) = slot.as_mut() {
                if indent > item.item_indent {
                    if !item.buf.is_empty() {
                        item.buf.push(' ');
                    }
                    item.buf.push_str(trimmed);
                } else {
                    flush_active_indented_item(slot, &mut groups);
                }
            }
        }
    }
    flush_active_indented_item(&mut active_left, &mut groups);
    flush_active_indented_item(&mut active_right, &mut groups);

    let mut candidates: Vec<&IndentedListGroup> = groups.values().collect();
    candidates.sort_by_key(|g| (g.min_indent, Reverse(g.marker_count), Reverse(g.max_indent)));
    candidates
        .into_iter()
        .find(|g| g.ref_count >= 1 && (unmarked_ref_count <= 1 || g.ref_count > unmarked_ref_count))
        .map(|g| g.max_indent)
}

fn detect_base_indent_marker(lines: &[&str], base_indent: usize) -> Option<usize> {
    let mut unmarked_ref_count = 0usize;
    let mut marked_block_count = 0usize;
    let mut marked_ref_count = 0usize;
    let mut first_marker_is_citation_list = false;
    let mut in_marked = false;
    let mut current = String::new();
    let mut awaiting_marker_body = false;

    let flush =
        |buf: &mut String, is_marked: bool, unmarked_refs: &mut usize, marked_refs: &mut usize| {
            if !buf.is_empty() {
                if looks_like_reference_entry(buf, is_marked) {
                    if is_marked {
                        *marked_refs += 1;
                    } else {
                        *unmarked_refs += 1;
                    }
                }
                buf.clear();
            }
        };

    for &line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !awaiting_marker_body {
                flush(
                    &mut current,
                    in_marked,
                    &mut unmarked_ref_count,
                    &mut marked_ref_count,
                );
            }
            continue;
        }
        if leading_indent(line) == base_indent {
            if awaiting_marker_body && !starts_with_ref_marker(trimmed) {
                current.push_str(trimmed);
                awaiting_marker_body = false;
                continue;
            }
            flush(
                &mut current,
                in_marked,
                &mut unmarked_ref_count,
                &mut marked_ref_count,
            );
            awaiting_marker_body = false;
            if starts_with_ref_marker(trimmed) {
                if !in_marked {
                    in_marked = true;
                    first_marker_is_citation_list =
                        strip_bracket_marker(trimmed).is_some() || trimmed.starts_with("1.");
                }
                marked_block_count += 1;
                let body = strip_ref_prefix(trimmed);
                awaiting_marker_body = body.is_empty();
                current.push_str(body);
            } else if !in_marked {
                current.push_str(trimmed);
            }
        } else if !current.is_empty() || awaiting_marker_body {
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(trimmed);
            awaiting_marker_body = false;
        }
    }
    flush(
        &mut current,
        in_marked,
        &mut unmarked_ref_count,
        &mut marked_ref_count,
    );

    if marked_block_count == 0 {
        return None;
    }
    let enter_marked = unmarked_ref_count == 0
        || marked_ref_count > unmarked_ref_count
        || (unmarked_ref_count == 1
            && marked_ref_count >= 1
            && (marked_block_count >= 2 || first_marker_is_citation_list));
    enter_marked.then_some(base_indent)
}

fn split_marked_entries(lines: &[&str], max_marker_indent: usize) -> Vec<ReferenceEntry> {
    let mut entries: Vec<ReferenceEntry> = Vec::new();
    let mut current: Option<String> = None;
    let mut awaiting_body = false;

    for &line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !awaiting_body
                && let Some(text) = current.take()
                && !text.is_empty()
            {
                entries.push(ReferenceEntry { marked: true, text });
            }
            continue;
        }
        let indent = leading_indent(line);
        if indent <= max_marker_indent && starts_with_ref_marker(trimmed) {
            if let Some(text) = current.take()
                && !text.is_empty()
            {
                entries.push(ReferenceEntry { marked: true, text });
            }
            let body = strip_ref_prefix(trimmed);
            awaiting_body = body.is_empty();
            current = Some(body.to_owned());
        } else if let Some(buf) = current.as_mut() {
            if !buf.is_empty() {
                buf.push(' ');
            }
            buf.push_str(trimmed);
            awaiting_body = false;
        }
    }

    if let Some(text) = current
        && !text.is_empty()
    {
        entries.push(ReferenceEntry { marked: true, text });
    }
    entries
}

fn split_unmarked_entries(lines: &[&str], base_indent: usize) -> Vec<ReferenceEntry> {
    let mut entries: Vec<ReferenceEntry> = Vec::new();
    let mut current = String::new();

    for &line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !current.is_empty() {
                entries.push(ReferenceEntry {
                    marked: false,
                    text: std::mem::take(&mut current),
                });
            }
            continue;
        }
        let indent = leading_indent(line);
        if indent == base_indent && !current.is_empty() {
            entries.push(ReferenceEntry {
                marked: false,
                text: std::mem::take(&mut current),
            });
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(trimmed);
    }

    if !current.is_empty() {
        entries.push(ReferenceEntry {
            marked: false,
            text: current,
        });
    }
    entries
}

fn extract_title_acronyms(entry: &ReferenceEntry, insert: &mut impl FnMut(String)) {
    let mut rest = entry.text.as_str();
    while let Some((open_idx, close_ch)) = find_next_open_quote(rest) {
        let after_open = &rest[open_idx..];
        let mut chars = after_open.chars();
        chars.next();
        let inside_start = chars.as_str();
        let Some(close_idx) = inside_start.find(close_ch) else {
            break;
        };
        let title = &inside_start[..close_idx];
        if let Some(acronym) = parse_leading_title_acronym(title) {
            insert(acronym);
        }
        rest = &inside_start[close_idx + close_ch.len_utf8()..];
    }
}

fn find_next_open_quote(text: &str) -> Option<(usize, char)> {
    text.char_indices().find_map(|(idx, ch)| match ch {
        '"' => Some((idx, '"')),
        '\u{201C}' => Some((idx, '\u{201D}')),
        _ => None,
    })
}

fn is_roman_numeral(seg: &str) -> bool {
    matches!(
        seg,
        "I" | "II" | "III" | "IV" | "V" | "VI" | "VII" | "VIII" | "IX" | "X" | "XI" | "XII"
    )
}

fn is_all_caps_alnum_acronym(seg: &str) -> bool {
    let upper_count = seg.bytes().filter(u8::is_ascii_uppercase).count();
    let has_digit = seg.bytes().any(|b| b.is_ascii_digit());
    let has_lower = seg.bytes().any(|b| b.is_ascii_lowercase());
    upper_count >= 2 && has_digit && !has_lower
}

fn parse_leading_title_acronym(title: &str) -> Option<String> {
    let trimmed = title.trim_start();
    let (prefix, _) = trimmed.split_once(':')?;
    let token = prefix.trim_end();
    if token.is_empty()
        || !token
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic())
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return None;
    }
    let has_consecutive_upper = token
        .as_bytes()
        .windows(2)
        .any(|w| w[0].is_ascii_uppercase() && w[1].is_ascii_uppercase());
    if !has_consecutive_upper && !token.split('-').any(is_all_caps_alnum_acronym) {
        return None;
    }
    // Reject titlecase + Roman numeral tokens such as `"Part-II:"` while allowing `"Auto-ARIMA:"`.
    if token.contains('-') {
        let mut has_non_roman_acronym_seg = false;
        for seg in token.split('-') {
            let seg_upper_pair = seg
                .as_bytes()
                .windows(2)
                .any(|w| w[0].is_ascii_uppercase() && w[1].is_ascii_uppercase());
            if (seg_upper_pair || is_all_caps_alnum_acronym(seg)) && !is_roman_numeral(seg) {
                has_non_roman_acronym_seg = true;
            }
        }
        if !has_non_roman_acronym_seg {
            return None;
        }
    }
    let folded = fold_ascii_alnum(token);
    (folded.len() >= 2).then_some(folded)
}

fn leading_indent(line: &str) -> usize {
    line.bytes()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .count()
}

/// Match numbered list items `1. ` through `999. ` while rejecting 4-digit years such as `2020.`.
fn strip_numbered_prefix_with_len(trimmed: &str) -> Option<(usize, &str)> {
    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=3).contains(&digits)
        && let Some(rest) = trimmed[digits..].strip_prefix('.')
        && (rest.is_empty() || rest.starts_with([' ', '\t']))
    {
        return Some((digits + 1, rest.trim_start()));
    }
    None
}

fn strip_numbered_prefix(trimmed: &str) -> Option<&str> {
    strip_numbered_prefix_with_len(trimmed).map(|(_, body)| body)
}

/// Match bare citation labels like `[1] ...` or `[Smith2020] ...` while rejecting Markdown links
/// (`[DOI](...)`), RST link targets (`[1]_`), and tagged prose (`[arXiv:2107.13462]`).
fn strip_bracket_marker_with_len(trimmed: &str) -> Option<(usize, &str)> {
    let rest = trimmed.strip_prefix('[')?;
    let end = rest.find(']')?;
    let label = &rest[..end];
    if label.is_empty() || label.contains([':', ' ', '\t']) {
        return None;
    }
    let after = &rest[end + 1..];
    if after.is_empty() || after.starts_with([' ', '\t']) {
        Some((end + 2, after.trim_start()))
    } else {
        None
    }
}

fn strip_bracket_marker(trimmed: &str) -> Option<&str> {
    strip_bracket_marker_with_len(trimmed).map(|(_, body)| body)
}

fn strip_indented_list_marker(trimmed: &str) -> Option<(usize, &str)> {
    strip_numbered_prefix_with_len(trimmed).or_else(|| strip_bracket_marker_with_len(trimmed))
}

fn strip_rst_citation_marker(trimmed: &str) -> Option<&str> {
    let after_dots = trimmed.strip_prefix("..")?.trim_start();
    let rest = after_dots.strip_prefix('[')?;
    let end = rest.find(']')?;
    if end == 0 {
        return None;
    }
    let after = &rest[end + 1..];
    if after.is_empty() || after.starts_with([' ', '\t']) {
        Some(after.trim_start())
    } else {
        None
    }
}

fn starts_with_ref_marker(trimmed: &str) -> bool {
    strip_rst_citation_marker(trimmed).is_some()
        || strip_bracket_marker(trimmed).is_some()
        || trimmed.starts_with("- ")
        || trimmed.starts_with("* ")
        || strip_numbered_prefix(trimmed).is_some()
}

fn strip_ref_prefix(s: &str) -> &str {
    if let Some(rest) = strip_rst_citation_marker(s) {
        return rest;
    }
    if let Some(rest) = strip_bracket_marker(s) {
        return rest;
    }
    if let Some(rest) = s.strip_prefix("- ").or_else(|| s.strip_prefix("* ")) {
        return rest.trim_start();
    }
    if let Some(rest) = strip_numbered_prefix(s) {
        return rest;
    }
    s
}

/// Skip one or more leading author initials such as `R. `, `R.B. `, `R. B. `, or `J.-P. `.
fn skip_leading_initials(mut s: &str) -> &str {
    while let Some((token, rest)) = split_first_token(s) {
        if !is_initial_token(token) || rest.is_empty() {
            break;
        }
        s = rest;
    }
    s
}

fn is_initial_token(token: &str) -> bool {
    let stripped = token.trim_end_matches(',');
    if stripped.is_empty() || !stripped.contains('.') {
        return false;
    }
    let mut chars = stripped.chars().peekable();
    let mut saw_initial = false;
    while let Some(ch) = chars.next() {
        if ch.is_uppercase() {
            if chars.next() != Some('.') {
                return false;
            }
            saw_initial = true;
            if chars.peek() == Some(&'-') {
                chars.next();
            }
        } else {
            return false;
        }
    }
    saw_initial
}

fn split_first_token(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    if s.is_empty() {
        return None;
    }
    let end = s.find([' ', '\t']).unwrap_or(s.len());
    Some((&s[..end], s[end..].trim_start()))
}

fn is_nobiliary_particle(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().as_str(),
        "de" | "del" | "della" | "der" | "di" | "du" | "la" | "le" | "van" | "von"
    )
}

fn skip_nobiliary_particles(mut s: &str) -> &str {
    while let Some((word, rest)) = s.split_once([' ', '\t']) {
        if is_nobiliary_particle(word) {
            s = rest.trim_start();
        } else {
            break;
        }
    }
    s
}

fn is_year_4_digits(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 4
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && !bytes.get(4).is_some_and(u8::is_ascii_digit)
        && s[..4]
            .parse::<u16>()
            .is_ok_and(|y| (1800..=2099).contains(&y))
}

fn starts_with_parenthesized_year(s: &str) -> bool {
    s.strip_prefix('(').is_some_and(is_year_4_digits)
}

/// Match a bare bibliography year like `2020.` or `2020,` (rejecting prose like `2021 from the web`).
fn starts_with_bare_year_delimited(s: &str) -> bool {
    is_year_4_digits(s)
        && s.as_bytes()
            .get(4)
            .is_none_or(|b| matches!(b, b'.' | b',' | b')' | b';'))
}

fn contains_bibliography_year(text: &str) -> bool {
    let bytes = text.as_bytes();
    for i in 0..bytes.len().saturating_sub(3) {
        if (i == 0 || !bytes[i - 1].is_ascii_digit())
            && bytes[i..i + 4].iter().all(u8::is_ascii_digit)
            && !bytes.get(i + 4).is_some_and(u8::is_ascii_digit)
            && let Ok(year) = text[i..i + 4].parse::<u16>()
            && (1800..=2099).contains(&year)
        {
            return true;
        }
    }
    false
}

fn is_non_surname_lead(word: &str) -> bool {
    matches!(
        word,
        "In" | "See"
            | "From"
            | "For"
            | "The"
            | "Note"
            | "Notes"
            | "Table"
            | "Figure"
            | "Section"
            | "Chapter"
            | "Appendix"
            | "Equation"
            | "Theorem"
            | "Lemma"
            | "Corollary"
            | "Copyright"
            | "Proceedings"
            | "Journal"
            | "However"
            | "Finally"
            | "Retrieved"
            | "Springer"
            | "Elsevier"
            | "Wiley"
            | "Cambridge"
            | "Oxford"
            | "Statistics"
            | "Forecasting"
    )
}

fn is_capitalized_name_word(word: &str) -> bool {
    let mut chars = word.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_uppercase()
        && chars.all(|ch| ch.is_alphabetic() || matches!(ch, '-' | '\'' | '\u{2019}'))
}

fn has_initial_before_title_or_year(s: &str) -> bool {
    let mut rest = s;
    for _ in 0..6 {
        let Some((tok, next)) = split_first_token(rest) else {
            break;
        };
        if tok.starts_with(['"', '\u{201C}', '(']) || is_year_4_digits(tok) {
            break;
        }
        if is_initial_token(tok) {
            return true;
        }
        rest = next;
    }
    false
}

fn after_comma_is_author_continuation(after_comma: &str, full_entry: &str, marked: bool) -> bool {
    let rest = after_comma.trim_start();
    if rest.starts_with("et al.") {
        return true;
    }
    let Some((first_tok, tail)) = split_first_token(rest) else {
        return false;
    };
    // `Smith, J.` / `Smith, R.B.` / `Smith, J.-P.`
    if is_initial_token(first_tok) {
        return true;
    }
    // `Smith, 2020.`
    let digits_trimmed = first_tok.trim_end_matches(['.', ',', ')']);
    if is_year_4_digits(digits_trimmed) {
        return true;
    }
    // `Smith, John (2020)` or `R. B. Cleveland, W. S. Cleveland (1990)`.
    let tok_clean = first_tok.trim_end_matches([',', '.']);
    if !is_capitalized_name_word(tok_clean) {
        return false;
    }
    if marked || contains_bibliography_year(full_entry) {
        if tail.is_empty()
            || first_tok.ends_with(',')
            || starts_with_parenthesized_year(tail)
            || tail.starts_with("et al.")
            || tail.starts_with("and ")
            || tail.starts_with("& ")
        {
            return true;
        }
        if let Some((second_tok, _)) = split_first_token(tail) {
            return is_initial_token(second_tok)
                || is_capitalized_name_word(second_tok.trim_end_matches([',', '.']));
        }
    }
    false
}

fn coauthor_name_has_initial(s: &str) -> bool {
    split_first_token(s).is_some_and(|(first, rest)| {
        is_initial_token(first)
            || (is_capitalized_name_word(first)
                && split_first_token(rest).is_some_and(|(second, _)| is_initial_token(second)))
    })
}

#[derive(Clone, Copy)]
struct AuthorContext<'a> {
    full_entry: &'a str,
    marked: bool,
    first_has_initial: bool,
}

fn coauthor_tail_is_boundary(coauthor_tail: &str, allow_colon: bool) -> bool {
    let tail_trimmed = coauthor_tail.trim_start();
    let after_period = coauthor_tail
        .strip_prefix('.')
        .unwrap_or(coauthor_tail)
        .trim_start();
    coauthor_tail.starts_with(',')
        || (allow_colon && coauthor_tail.starts_with(':'))
        || after_period.starts_with(['(', '[', '"', '\u{201C}'])
        || starts_with_bare_year_delimited(after_period)
        || tail_trimmed.starts_with("and ")
        || tail_trimmed.starts_with("& ")
        || (coauthor_tail.starts_with([' ', '\t'])
            && (tail_trimmed.starts_with("et al.")
                || split_first_token(tail_trimmed).is_some_and(|(tok, _)| is_initial_token(tok))))
}

fn has_valid_author_tail(after: &str, ctx: AuthorContext<'_>) -> bool {
    if let Some(after_comma) = after.strip_prefix(',') {
        return after_comma_is_author_continuation(after_comma, ctx.full_entry, ctx.marked);
    }
    if !after.starts_with([' ', '\t']) {
        return false;
    }
    let rest = after.trim_start();
    if starts_with_parenthesized_year(rest)
        || starts_with_bare_year_delimited(rest)
        || rest.starts_with("et al.")
    {
        return true;
    }
    // `Smith and Jones (2020)` / `Box & Jenkins (1976)`: require capitalized co-author followed by
    // an author boundary so prose titles like
    // `Data and Methods for Regional Weather Forecasting (2020)` are rejected.
    if let Some((coauthor, is_ampersand)) = rest
        .strip_prefix("and ")
        .map(|s| (s, false))
        .or_else(|| rest.strip_prefix("& ").map(|s| (s, true)))
    {
        let allow_colon = is_ampersand || ctx.first_has_initial;
        let coauthor = skip_nobiliary_particles(skip_leading_initials(coauthor.trim_start()));
        let (coauthor_word, coauthor_tail) = take_name_word(coauthor);
        if !is_capitalized_name_word(coauthor_word) || is_non_surname_lead(coauthor_word) {
            return false;
        }
        let mut valid_coauthor_end = coauthor_tail_is_boundary(coauthor_tail, allow_colon);
        if !valid_coauthor_end && ctx.first_has_initial && coauthor_tail.starts_with([' ', '\t']) {
            // `John P. Smith and Jane Parker (1990)` / `J. Smith & Jane Parker (1990)`.
            let next_rest = skip_nobiliary_particles(coauthor_tail.trim_start());
            let (surname_word, surname_tail) = take_name_word(next_rest);
            if is_capitalized_name_word(surname_word)
                && !is_non_surname_lead(surname_word)
                && coauthor_tail_is_boundary(surname_tail, allow_colon)
            {
                valid_coauthor_end = true;
            }
        }
        return valid_coauthor_end && (ctx.marked || contains_bibliography_year(ctx.full_entry));
    }
    false
}

fn take_name_word(s: &str) -> (&str, &str) {
    let end = s
        .char_indices()
        .find(|&(_, ch)| !ch.is_alphabetic() && !matches!(ch, '-' | '\'' | '\u{2019}'))
        .map_or(s.len(), |(idx, _)| idx);
    (&s[..end], &s[end..])
}

/// Disambiguate `Hyndman R.J., Koehler A. (2006)` (surname + trailing initials) from
/// `John P. Smith (2020)` / `Rob J. Hyndman (2021)` (given name + middle initial + surname).
fn parse_word_followed_by_initials(
    first_word: &str,
    after_first: &str,
    full_entry: &str,
    marked: bool,
) -> Option<String> {
    let mut cursor = after_first.trim_start();
    let mut saw_initial = false;
    let mut last_ended_with_comma = false;

    while let Some((tok, rest)) = split_first_token(cursor) {
        if !is_initial_token(tok) {
            break;
        }
        saw_initial = true;
        last_ended_with_comma = tok.ends_with(',');
        cursor = rest;
        if last_ended_with_comma {
            break;
        }
    }
    if !saw_initial {
        return None;
    }

    // If the initial ended with `,` (e.g. `Hyndman R.J., ...`) or is directly followed by a year,
    // `et al.`, `and`, or `&`, then `first_word` is the surname.
    if last_ended_with_comma
        || starts_with_parenthesized_year(cursor)
        || starts_with_bare_year_delimited(cursor)
        || cursor.starts_with("et al.")
        || cursor.starts_with("and ")
        || cursor.starts_with("& ")
    {
        let folded = fold_ascii_letters(first_word);
        return (folded.len() >= 4).then_some(folded);
    }

    // Otherwise, check if the initial precedes the actual surname (`John P. Smith (2020)`).
    let after_particles = skip_nobiliary_particles(cursor);
    let (surname, tail) = take_name_word(after_particles);
    let ctx = AuthorContext {
        full_entry,
        marked,
        first_has_initial: true,
    };
    if !surname.is_empty()
        && is_capitalized_name_word(surname)
        && !is_non_surname_lead(surname)
        && has_valid_author_tail(tail, ctx)
    {
        let folded = fold_ascii_letters(surname);
        return (folded.len() >= 4).then_some(folded);
    }
    None
}

fn is_org_or_title_tail(word: &str) -> bool {
    matches!(
        word,
        "Analysis"
            | "Agency"
            | "Association"
            | "Bank"
            | "Bureau"
            | "Center"
            | "Centre"
            | "Classification"
            | "Commission"
            | "Committee"
            | "Computing"
            | "Contributors"
            | "Council"
            | "Data"
            | "Department"
            | "Developers"
            | "Documentation"
            | "Economics"
            | "Estimation"
            | "Filter"
            | "Finance"
            | "Forecasting"
            | "Forests"
            | "Group"
            | "Inference"
            | "Institute"
            | "Laboratory"
            | "Learning"
            | "Methods"
            | "Model"
            | "Models"
            | "Networks"
            | "Optimization"
            | "Organization"
            | "Press"
            | "Processing"
            | "Regression"
            | "Report"
            | "Research"
            | "Reserve"
            | "Series"
            | "Smoothing"
            | "Society"
            | "Statistics"
            | "Systems"
            | "Team"
            | "Theory"
            | "University"
            | "Validation"
    )
}

fn has_quoted_title_after_parenthesized_year(s: &str) -> bool {
    if !starts_with_parenthesized_year(s) {
        return false;
    }
    let Some((_, after_paren)) = s.split_once(')') else {
        return false;
    };
    after_paren
        .trim_start_matches(['.', ',', ':', ' ', '\t'])
        .starts_with(['"', '\u{201C}'])
}

fn parse_first_author_surname(entry: &ReferenceEntry) -> Option<String> {
    let text = to_nfc(&entry.text);
    let after_initials = skip_leading_initials(&text);
    let first_has_initial = after_initials.len() < text.len();
    let rest = skip_nobiliary_particles(after_initials);
    let (first_word, after_first) = take_name_word(rest);
    if first_word.is_empty()
        || !is_capitalized_name_word(first_word)
        || is_non_surname_lead(first_word)
    {
        return None;
    }

    let ctx = AuthorContext {
        full_entry: &text,
        marked: entry.marked,
        first_has_initial,
    };
    if has_valid_author_tail(after_first, ctx) {
        let folded = fold_ascii_letters(first_word);
        return (folded.len() >= 4).then_some(folded);
    }

    if after_first.starts_with([' ', '\t']) {
        if let Some(surname) =
            parse_word_followed_by_initials(first_word, after_first, &text, entry.marked)
        {
            return Some(surname);
        }

        // Accept:
        // - `Given Surname, <coauthor with initial>` (`Kasun Bandara, Rob J. Hyndman (2021)`),
        // - `Given Surname and/& <coauthor with initial>` (`John Smith and Jane P. Parker (2020)`),
        // - explicitly marked `Given Surname (YYYY)` (`.. [1] John Smith (2020). "MSTL: ..."`),
        // while rejecting plain titles/organizations (`Deep Learning, Goodfellow et al.`,
        // `Neural Networks and Deep Learning. M. Nielsen (2015).`,
        // `World Health Organization (2020)`, `European Central Bank (2020)`).
        let second_rest = skip_nobiliary_particles(after_first.trim_start());
        let (second_word, after_second) = take_name_word(second_rest);
        if !second_word.is_empty()
            && is_capitalized_name_word(second_word)
            && !is_non_surname_lead(second_word)
            && (after_second
                .strip_prefix(',')
                .is_some_and(has_initial_before_title_or_year)
                || after_second
                    .trim_start()
                    .strip_prefix("and ")
                    .or_else(|| after_second.trim_start().strip_prefix("& "))
                    .is_some_and(coauthor_name_has_initial)
                || (entry.marked
                    && !is_org_or_title_tail(second_word)
                    && after_second.starts_with([' ', '\t'])
                    && has_quoted_title_after_parenthesized_year(after_second.trim_start())))
        {
            let folded = fold_ascii_letters(second_word);
            return (folded.len() >= 4).then_some(folded);
        }
    }

    None
}

fn fold_ascii_letters(input: &str) -> String {
    if input.is_ascii() {
        input
            .bytes()
            .filter(u8::is_ascii_alphabetic)
            .map(|b| b.to_ascii_lowercase() as char)
            .collect()
    } else {
        input
            .nfkd()
            .filter(char::is_ascii_alphabetic)
            .map(|c| c.to_ascii_lowercase())
            .collect()
    }
}

fn fold_ascii_alnum(input: &str) -> String {
    if input.is_ascii() {
        input
            .bytes()
            .filter(u8::is_ascii_alphanumeric)
            .map(|b| b.to_ascii_lowercase() as char)
            .collect()
    } else {
        input
            .nfkd()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect()
    }
}

/// Normalize an identifier word by stripping Unicode combining marks via NFKD while preserving
/// non-ASCII base letters (so `Müller` folds to `muller`, while `webelβ` stays `webelβ`).
fn normalize_identifier_word(input: &str) -> String {
    if input.is_ascii() {
        input
            .bytes()
            .filter(u8::is_ascii_alphanumeric)
            .map(|b| b.to_ascii_lowercase() as char)
            .collect()
    } else {
        let mut out = String::with_capacity(input.len());
        for ch in input.nfkd() {
            if ch.is_alphanumeric() {
                for lower in ch.to_lowercase() {
                    out.push(lower);
                }
            }
        }
        out
    }
}

/// Split an identifier or `Literal` option into normalized words (splitting `snake_case`,
/// `camelCase`, and letter/digit transitions) alongside unsplit alphanumeric chunks (so
/// digit-containing source words such as `x13`, `h2o`, and `n4sid` match `H2O_FRAME` and
/// `N4SIDModel`).
fn split_identifier_words(raw: &str) -> (Vec<String>, Vec<String>) {
    let mut words = Vec::new();
    let mut raw_chunks = Vec::new();
    for chunk in raw.split(|c: char| !c.is_alphanumeric()) {
        if chunk.is_empty() {
            continue;
        }
        let chars: Vec<(usize, char)> = chunk.char_indices().collect();
        let mut camel_start = 0usize;
        let mut seg_had_lowercase = chars[0].1.is_lowercase();
        for idx in 1..chars.len() {
            let prev = chars[idx - 1].1;
            let curr = chars[idx].1;
            let next = chars.get(idx + 1).map(|&(_, c)| c);
            let camel_split = (curr.is_uppercase() && prev.is_lowercase())
                || (curr.is_uppercase()
                    && prev.is_numeric()
                    && (next.is_some_and(char::is_lowercase) || seg_had_lowercase))
                || (curr.is_uppercase()
                    && prev.is_uppercase()
                    && next.is_some_and(char::is_lowercase));
            if camel_split {
                push_chunk_words(
                    &chunk[camel_start..chars[idx].0],
                    &mut words,
                    &mut raw_chunks,
                );
                camel_start = chars[idx].0;
                seg_had_lowercase = false;
            }
            if curr.is_lowercase() {
                seg_had_lowercase = true;
            }
        }
        push_chunk_words(&chunk[camel_start..], &mut words, &mut raw_chunks);
    }
    (words, raw_chunks)
}

fn push_chunk_words(segment: &str, words: &mut Vec<String>, raw_chunks: &mut Vec<String>) {
    let normalized = normalize_identifier_word(segment);
    if normalized.is_empty() {
        return;
    }
    let has_digit = normalized.chars().any(char::is_numeric);
    let has_alpha = normalized.chars().any(char::is_alphabetic);
    if !(has_digit && has_alpha) {
        words.push(normalized);
        return;
    }
    raw_chunks.push(normalized.clone());
    let mut start = 0usize;
    let mut prev_is_digit = None;
    for (idx, ch) in normalized.char_indices() {
        let is_digit = ch.is_numeric();
        if let Some(prev) = prev_is_digit
            && prev != is_digit
        {
            words.push(normalized[start..idx].to_owned());
            start = idx;
        }
        prev_is_digit = Some(is_digit);
    }
    if start < normalized.len() {
        words.push(normalized[start..].to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_extractors_handle_surnames_acronyms_nfkd_and_word_splitting() {
        assert_eq!(
            extract_surname_from_dir_name("webel2025study").as_deref(),
            Some("webel")
        );
        assert_eq!(
            extract_surname_from_dir_name("müller2024paper").as_deref(),
            Some("muller")
        );
        // NFD-decomposed macOS directory name (`u` + combining diaeresis).
        assert_eq!(
            extract_surname_from_dir_name("mu\u{0308}ller2025study").as_deref(),
            Some("muller")
        );
        assert_eq!(extract_surname_from_dir_name("kim2025short"), None);
        assert_eq!(extract_surname_from_dir_name("Webel2025Upper"), None);
        assert_eq!(extract_surname_from_dir_name("webel20251"), None);

        // Unclosed quote in entry 1 must not hide acronyms in entry 2; Auto-ARIMA is accepted.
        let entries = split_reference_entries(&[
            r#".. [1] Smith (2020). "Broken unclosed title"#,
            r#".. [2] Bandara (2021). "MSTL: A Seasonal-Trend"#,
            r#"   Decomposition Algorithm.""#,
            r#".. [3] Chen (2016). "XGBoost: A Scalable System.""#,
            r#".. [4] Hyndman (2008). "Auto-ARIMA: Automatic Forecasting.""#,
            r#".. [5] LeDell (2020). "H2O: Scalable Machine Learning.""#,
            r#".. [6] LeDell (2021). "Auto-H2O: Automated ML.""#,
            r#".. [7] Hyndman (2021). "Forecasting: Principles and Practice.""#,
            r#".. [8] Anon (2022). "Part-II: Not an acronym.""#,
            r#".. [9] Anon (2022). "Part2B: Not an acronym.""#,
        ]);
        let mut acronyms = Vec::new();
        for entry in &entries {
            extract_title_acronyms(entry, &mut |w| acronyms.push(w));
        }
        assert_eq!(
            acronyms,
            vec!["mstl", "xgboost", "autoarima", "h2o", "autoh2o"]
        );

        // Marked section with multiline `.. [1]`, NFD accents, and common author formats.
        let marked_entries = split_reference_entries(&[
            "See the following references:",
            ".. [1]",
            "   Mu\u{0308}ller, A., & Lee, B. (2019). \"MSTL: A model.\"",
            "   Journal of Statistics, 10(2), 1-20.",
            "   37. Springer.",
            ".. [2] R.B. Cleveland, W.S. Cleveland (1990). \"STL: ...\"",
            ".. [3] Hyndman R.J., Koehler A. (2006). \"Another look.\"",
            ".. [4] J.-P. Bouchaud (2003). \"Theory.\"",
            ".. [5] Kasun Bandara, Rob J. Hyndman (2021). \"MSTL: ...\"",
            ".. [6] van der Waals, J. D. (1873). \"Continuity.\"",
            ".. [7] Lee, K. (2020). \"Short surname.\"",
            ".. [8] Smith, et al. (2020). \"Comma et al.\"",
            ".. [9] John P. Smith (2020). \"Middle initial.\"",
            ".. [10] Rob J. Hyndman (2021). \"Short given + initial.\"",
            ".. [11] John Smith and Jane P. Parker (2020). \"Coauthor initial.\"",
            ".. [12] Data and Methods for Regional Weather Forecasting (2020).",
            ".. [13] Deep Learning, Goodfellow et al. (2016).",
            ".. [14] Time Series Analysis, Box and Jenkins (1976).",
            ".. [15] Time Series and Panel Data (2015).",
            ".. [16] Deep Learning and Neural Networks for Image Classification (2020).",
            ".. [17] European Central Bank (2020). \"Report.\"",
        ]);
        let marked_surnames: Vec<String> = marked_entries
            .iter()
            .filter_map(parse_first_author_surname)
            .collect();
        assert_eq!(
            marked_surnames,
            vec![
                "muller",
                "cleveland",
                "hyndman",
                "bouchaud",
                "bandara",
                "waals",
                "smith",
                "smith",
                "hyndman",
                "smith",
            ]
        );
    }

    #[test]
    fn reference_entry_splitter_handles_alignment_intro_lines_and_wrapped_continuations() {
        // Right-aligned numbered list (` 8.`, ` 9.`, `10.`) and indented list after plain intro.
        let right_aligned = split_reference_entries(&[
            " 8. Hyndman, R. J. (2008). \"MSTL: ...\"",
            " 9. Cleveland, R. B. (1990). \"STL: ...\"",
            "10. Parker, J. (2020). \"Notes.\"",
        ]);
        let ra_surnames: Vec<String> = right_aligned
            .iter()
            .filter_map(parse_first_author_surname)
            .collect();
        assert_eq!(ra_surnames, vec!["hyndman", "cleveland", "parker"]);

        let indented_entries = split_reference_entries(&[
            "See the following",
            "  1. Smith, J. (2020). \"Indented numbered.\"",
        ]);
        let indented_surnames: Vec<String> = indented_entries
            .iter()
            .filter_map(parse_first_author_surname)
            .collect();
        assert_eq!(indented_surnames, vec!["smith"]);

        // Wrapped title ending in `:` followed by indented `37. Springer.` stays unmarked.
        let wrapped_colon = split_reference_entries(&[
            "Smith (2020). \"MSTL:",
            "   A seasonal model.\" Journal, vol.",
            "   37. Springer.",
        ]);
        let wc_surnames: Vec<String> = wrapped_colon
            .iter()
            .filter_map(parse_first_author_surname)
            .collect();
        assert_eq!(wc_surnames, vec!["smith"]);
        let mut wc_acronyms = Vec::new();
        for entry in &wrapped_colon {
            extract_title_acronyms(entry, &mut |w| wc_acronyms.push(w));
        }
        assert_eq!(wc_acronyms, vec!["mstl"]);

        // Unmarked section keeps entries before indented marker-like continuations (`37. Springer.`),
        // Markdown/arXiv links, and wrapped 4-digit years, accepts `Smith 2020.`, and rejects
        // wrapped journal/publisher/org/prose lines.
        let unmarked_entries = split_reference_entries(&[
            r#"Bandara, K., Hyndman, R. J., & Bergmeir, C. (2021). "MSTL: A Seasonal-Trend"#,
            r#"   Decomposition Algorithm." Journal, vol."#,
            "   37. Springer.",
            "[arXiv:2107.13462](https://arxiv.org/abs/2107.13462)",
            "2020. \"Wrapped year line.\"",
            "Smith 2020.",
            "Forecasting, 37(4), 1748-1764.",
            "Springer, New York.",
            "Statistics and Computing.",
            "Statistics and Computing, 10(2), 1-20.",
            "Retrieved 2021 from the web.",
            "However, we adapt Smith (2020).",
            "World Health Organization (2020). \"Report.\"",
        ]);
        let unmarked_surnames: Vec<String> = unmarked_entries
            .iter()
            .filter_map(parse_first_author_surname)
            .collect();
        assert_eq!(unmarked_surnames, vec!["bandara", "smith"]);
        let mut unmarked_acronyms = Vec::new();
        for entry in &unmarked_entries {
            extract_title_acronyms(entry, &mut |w| unmarked_acronyms.push(w));
        }
        assert_eq!(unmarked_acronyms, vec!["mstl"]);

        // Multi-line/dated intro before `.. [1]` (including indented RST markers) enters marked
        // mode, while unmarked bibliographies before trailing notes or flush-left numbers stay
        // unmarked.
        let multiline_intro = split_reference_entries(&[
            "See Hyndman (2021) for an overview.",
            "The \"classic\" papers:",
            ".. [1] Bandara, K. (2021). \"MSTL: A Seasonal Model.\"",
        ]);
        assert_eq!(
            multiline_intro
                .iter()
                .filter_map(parse_first_author_surname)
                .collect::<Vec<_>>(),
            vec!["bandara"]
        );

        let indented_rst =
            split_reference_entries(&["See Hyndman (2021).", "  .. [1] Cleveland, R. B. (1990)."]);
        assert_eq!(
            indented_rst
                .iter()
                .filter_map(parse_first_author_surname)
                .collect::<Vec<_>>(),
            vec!["cleveland"]
        );

        let trailing_note = split_reference_entries(&[
            "Cleveland, R. B. (1990). \"STL: A Seasonal-Trend Decomposition.\"",
            "Bandara, K. (2021). \"MSTL: A Seasonal Model.\"",
            "",
            "- Adapted from the R package.",
        ]);
        assert_eq!(
            trailing_note
                .iter()
                .filter_map(parse_first_author_surname)
                .collect::<Vec<_>>(),
            vec!["cleveland", "bandara"]
        );

        let flush_left_num = split_reference_entries(&[
            "Smith, J. (2020). \"A title.\" Journal, vol.",
            "37. Springer.",
        ]);
        assert_eq!(
            flush_left_num
                .iter()
                .filter_map(parse_first_author_surname)
                .collect::<Vec<_>>(),
            vec!["smith"]
        );

        let author_before_indented_num = split_reference_entries(&[
            "Smith, J. Journal of Testing, vol.",
            "   37. Springer.",
            "Cleveland, R. B. (1990). \"STL: ...\"",
        ]);
        assert_eq!(
            author_before_indented_num
                .iter()
                .filter_map(parse_first_author_surname)
                .collect::<Vec<_>>(),
            vec!["smith", "cleveland"]
        );
    }

    #[test]
    fn coauthor_boundary_and_title_rejection_cases() {
        for valid in [
            "John P. Smith and Jane Parker (1990)",
            "J. Smith & Jane Parker (1990)",
            "Smith and Jones. (2020). \"Title.\"",
            "Smith and Jones. 2020. Title.",
            "Smith and Jones \"Title\" (2020)",
            "Smith and Jones [2020]",
            "Smith and Jones (in press, 2020)",
            "Smith and Jones and Brown (2020)",
            "Smith & Jones: Title (2020)",
        ] {
            let entry = ReferenceEntry {
                marked: false,
                text: valid.to_string(),
            };
            assert_eq!(
                parse_first_author_surname(&entry).as_deref(),
                Some("smith"),
                "expected `smith` for `{valid}`"
            );
        }

        for rejected in [
            "Neural Networks and Deep Learning. M. Nielsen (2015).",
            "Time Series and Panel Data, M. H. Pesaran (2015).",
            "Applied Regression and Multilevel Models. A. Gelman, J. Hill (2006).",
            "Data and Methods for Regional Weather Forecasting (2020).",
        ] {
            let entry = ReferenceEntry {
                marked: false,
                text: rejected.to_string(),
            };
            assert_eq!(
                parse_first_author_surname(&entry),
                None,
                "must reject title `{rejected}`"
            );
        }
    }

    #[test]
    fn encoded_and_concatenated_references_docstrings_are_collected() {
        let tmp = std::env::temp_dir().join(format!("xpx-ref-encoded-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).expect("create tmp");
        fs::write(
            tmp.join("concat.py"),
            "\"Ref\" \"erences\\n----------\\nSmith, J. (2020). \\\"MSTL: A Model.\\\"\\n\"\n",
        )
        .expect("write concat.py");
        fs::write(
            tmp.join("escaped.py"),
            "\"Ref\\x65rences\\n----------\\nParker, K. (2021).\\n\"\n",
        )
        .expect("write escaped.py");

        let cfg = Config::parse_xpx_toml(
            "[references]\ntitle-acronym-paths = [\".\"]\nsurname-reference-paths = [\".\"]\n",
            &tmp,
            None,
        )
        .expect("valid config");
        let refs = cfg.collected_references();
        assert!(refs.matches_name("smith_rate"));
        assert!(refs.matches_name("mstl_model"));
        assert!(refs.matches_name("parker_rate"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_reference_root_preserves_project_relative_excludes() {
        use std::os::unix::fs::symlink;

        let tmp = std::env::temp_dir().join(format!("xpx-ref-symlink-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let proj = tmp.join("proj");
        let real_lib = tmp.join("real_lib");
        fs::create_dir_all(&proj).expect("create proj");
        fs::create_dir_all(real_lib.join("vendor")).expect("create vendor");
        fs::write(
            real_lib.join("vendor/skip.py"),
            "\"\"\"Doc.\n\nReferences\n----------\nCleveland, R. B. (1990).\n\"\"\"\n",
        )
        .expect("write skip.py");
        fs::write(
            real_lib.join("keep.py"),
            "\"\"\"Doc.\n\nReferences\n----------\nHyndman, R. J. (2008).\n\"\"\"\n",
        )
        .expect("write keep.py");
        symlink(&real_lib, proj.join("lib")).expect("symlink lib");

        let cfg = Config::parse_xpx_toml(
            "extend-exclude = [\"lib/vendor\"]\n[references]\nsurname-reference-paths = [\"lib\"]\n",
            &proj,
            None,
        )
        .expect("valid config");
        let refs = cfg.collected_references();
        assert!(refs.matches_name("hyndman_rate"));
        assert!(!refs.matches_name("cleveland_rate"));

        // Aliased roots (`real_lib` + symlink `lib`) keep each root's own exclusions regardless of
        // whether `title-acronym-paths` or `surname-reference-paths` lists the symlink.
        let alias_cfg = Config::parse_xpx_toml(
            "extend-exclude = [\"lib/vendor\"]\n[references]\ntitle-acronym-paths = [\"../real_lib\"]\nsurname-reference-paths = [\"lib\"]\n",
            &proj,
            None,
        )
        .expect("valid alias config");
        let alias_refs = alias_cfg.collected_references();
        assert!(alias_refs.matches_name("hyndman_rate"));
        assert!(
            !alias_refs.matches_name("cleveland_rate"),
            "surname exclusion on `lib/vendor` must not be bypassed by acronym root `../real_lib`"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn identifier_matching_handles_digits_nfd_and_unicode_char_thresholds() {
        let word_counts: FxHashMap<String, usize> = ["h2o", "n4sid", "levy", "αβγ"]
            .into_iter()
            .map(|w| (w.to_string(), 1))
            .collect();
        let refs = CollectedReferences::from_components(
            word_counts,
            FxHashSet::default(),
            FxHashSet::default(),
            FxHashMap::default(),
        );
        assert!(refs.matches_name("H2O"));
        assert!(refs.matches_name("H2O_FRAME"));
        assert!(refs.matches_name("N4SID_ORDER"));
        assert!(refs.matches_name("N4SIDModel"));
        assert!(refs.matches_name("Le\u{0301}vy"));
        assert!(
            !refs.matches_name("α_βγ"),
            "3-char non-ASCII word (6 UTF-8 bytes) must not match joined consecutive words"
        );
    }

    #[test]
    fn long_word_matcher_handles_long_repeated_segments() {
        let word_counts: FxHashMap<String, usize> = [
            (format!("{}z", "a".repeat(2400)), 1),
            ("hyndman".to_string(), 1),
        ]
        .into_iter()
        .collect();
        let refs = CollectedReferences::from_components(
            word_counts,
            FxHashSet::default(),
            FxHashSet::default(),
            FxHashMap::default(),
        );
        let mismatch_b = "b_".repeat(2400);
        let mismatch_a = "a_".repeat(2400);
        let matched = format!("{}_hynd_man", "a_".repeat(1200));
        assert!(!refs.matches_name(&mismatch_b));
        assert!(!refs.matches_name(&mismatch_a));
        assert!(refs.matches_name(&matched));
    }

    #[test]
    fn base_indent_marker_detection_and_colon_title_exclusions() {
        // Intro citing an author before a marked list enters marked mode even when item 1 has a
        // short surname or wraps its year onto a continuation line.
        for lines in [
            vec![
                "Hyndman (2021) reviews these methods.",
                "1. Cleveland, R. B. (1990). Title.",
                "2. Bandara, K. (2021). Title.",
            ],
            vec![
                "Hyndman (2021) reviews these methods.",
                "1. Cleveland",
                "   (1990). Title.",
                "2. Bandara, K. (2021). Title.",
            ],
        ] {
            let entries = split_reference_entries(&lines);
            assert_eq!(
                entries
                    .iter()
                    .filter_map(parse_first_author_surname)
                    .collect::<Vec<_>>(),
                vec!["cleveland", "bandara"]
            );
        }

        let short_first_item = split_reference_entries(&[
            "Hyndman (2021) reviews these methods.",
            "1. Box, G. E. P. (1976). Title.",
            "2. Cleveland, R. B. (1990). Title.",
        ]);
        assert_eq!(
            short_first_item
                .iter()
                .filter_map(parse_first_author_surname)
                .collect::<Vec<_>>(),
            vec!["cleveland"]
        );

        let multiline_bracket = split_reference_entries(&[
            "Hyndman (2021) reviews these methods.",
            "[1]",
            "    Cleveland, R. B. (1990).",
        ]);
        assert_eq!(
            multiline_bracket
                .iter()
                .filter_map(parse_first_author_surname)
                .collect::<Vec<_>>(),
            vec!["cleveland"]
        );

        // Trailing notes (even citing authors or acronyms) and flush-left wrapped publisher lines
        // must not discard preceding unmarked bibliographies.
        let trailing_citation_note = split_reference_entries(&[
            "Cleveland, R. B. (1990). Title.",
            "Bandara, K. (2021). Title.",
            "",
            "- Smith (2020) gives an overview.",
        ]);
        assert_eq!(
            trailing_citation_note
                .iter()
                .filter_map(parse_first_author_surname)
                .collect::<Vec<_>>(),
            vec!["cleveland", "bandara"]
        );

        let trailing_publisher_num = split_reference_entries(&[
            "Cleveland, R. B. (1990). Title. Journal, vol.",
            "37. Birkhauser, 2010.",
        ]);
        assert_eq!(
            trailing_publisher_num
                .iter()
                .filter_map(parse_first_author_surname)
                .collect::<Vec<_>>(),
            vec!["cleveland"]
        );

        let wrapped_unmarked = split_reference_entries(&[
            "Cleveland, William S.",
            "    (1990). \"STL: A Seasonal-Trend Decomposition.\"",
            "",
            "- Adapted from the R package.",
        ]);
        assert_eq!(
            wrapped_unmarked
                .iter()
                .filter_map(parse_first_author_surname)
                .collect::<Vec<_>>(),
            vec!["cleveland"]
        );

        let wrapped_short_surname = split_reference_entries(&[
            "Box, G. E. P. (1976). \"ARIMA:",
            "    Time Series Analysis.\"",
            "- Adapted from the R package.",
        ]);
        let mut acronyms = Vec::new();
        for entry in &wrapped_short_surname {
            extract_title_acronyms(entry, &mut |w| acronyms.push(w));
        }
        assert_eq!(acronyms, vec!["arima"]);

        for (text, marked) in [
            ("Trees and Forests: A Survey (2019).", false),
            ("Bias and Variance: A Primer (2019).", true),
        ] {
            let entry = ReferenceEntry {
                marked,
                text: text.to_string(),
            };
            assert_eq!(parse_first_author_surname(&entry), None, "{text}");
        }
    }

    #[test]
    fn indented_dated_lists_flush_brackets_and_marked_given_surnames() {
        // Indented numbered list after dated intro, flush-left `[1]` body, and marked
        // `Given Surname (YYYY)` citation.
        let dated_indented = split_reference_entries(&[
            "Hyndman (2021) reviews these methods.",
            "  1. Cleveland, R. B. (1990). Title.",
            "  2. Bandara, K. (2021). Title.",
        ]);
        assert_eq!(
            dated_indented
                .iter()
                .filter_map(parse_first_author_surname)
                .collect::<Vec<_>>(),
            vec!["cleveland", "bandara"]
        );

        let flush_bracket_body = split_reference_entries(&[
            "Hyndman (2021) reviews these methods.",
            "[1]",
            "Cleveland, R. B. (1990).",
        ]);
        assert_eq!(
            flush_bracket_body
                .iter()
                .filter_map(parse_first_author_surname)
                .collect::<Vec<_>>(),
            vec!["cleveland"]
        );

        let marked_given_surname = ReferenceEntry {
            marked: true,
            text: "John Smith (2020). \"MSTL: A seasonal model.\"".to_string(),
        };
        assert_eq!(
            parse_first_author_surname(&marked_given_surname).as_deref(),
            Some("smith")
        );

        // Marked titles/organizations without quoted titles or with org/method tails stay rejected.
        for rejected in [
            "Kalman Filter (1960). \"A New\".",
            "Google Research (2020). \"TimesFM: x\".",
            "Random Forests (2001).",
            "Exponential Smoothing (2008). Springer.",
            "Cross Validation (2008).",
            "Federal Reserve (2008).",
        ] {
            let entry = ReferenceEntry {
                marked: true,
                text: rejected.to_string(),
            };
            assert_eq!(parse_first_author_surname(&entry), None, "{rejected}");
        }

        // Unmarked bibliography followed by indented numbered notes keeps the unmarked entries.
        let unmarked_before_indented = split_reference_entries(&[
            "Cleveland, R. B. (1990). Title.",
            "Bandara, K. (2021). Title.",
            "",
            "  1. Smith (2020) gives an overview.",
            "  2. Additional note.",
        ]);
        assert_eq!(
            unmarked_before_indented
                .iter()
                .filter_map(parse_first_author_surname)
                .collect::<Vec<_>>(),
            vec!["cleveland", "bandara"]
        );
    }

    #[test]
    fn indented_citation_lists_nested_right_aligned_and_relative_dot_root() {
        // Wrapped unmarked entry after indented notes and trailing unmarked entries must not be
        // misattributed to the indented notes.
        let wrapped_after_notes = split_reference_entries(&[
            "Cleveland, R. B. (1990). Title.",
            "  1. Note one.",
            "  2. Note two.",
            "Bandara, K.",
            "    (2021). \"MSTL: A Model.\"",
        ]);
        assert_eq!(
            wrapped_after_notes
                .iter()
                .filter_map(parse_first_author_surname)
                .collect::<Vec<_>>(),
            vec!["cleveland", "bandara"]
        );

        let interleaved_notes = split_reference_entries(&[
            "Cleveland, R. B. (1990). Title.",
            "  1. Smithson (2020) gives an overview.",
            "  2. Additional note.",
            "Bandara, K. (2021). Title.",
            "Parker, K. (2022). Title.",
        ]);
        assert_eq!(
            interleaved_notes
                .iter()
                .filter_map(parse_first_author_surname)
                .collect::<Vec<_>>(),
            vec!["cleveland", "bandara", "parker"]
        );

        // Non-citation notes at a shallower indent must not mask an indented citation list deeper.
        let deeper_citations = split_reference_entries(&[
            "Hyndman (2021) reviews these methods.",
            "  1. Background reading.",
            "  2. More reading.",
            "    [1] Smithson, J. (2020). Title.",
            "    [2] Parker, K. (2020). Title.",
        ]);
        assert_eq!(
            deeper_citations
                .iter()
                .filter_map(parse_first_author_surname)
                .collect::<Vec<_>>(),
            vec!["smithson", "parker"]
        );

        // Right-aligned indented numbered lists after a dated intro keep narrower numbers too.
        let right_aligned = split_reference_entries(&[
            "Hyndman (2021) reviews these methods.",
            "   8. Cleveland, R. B. (1990). Title.",
            "   9. Bandara, K. (2021). Title.",
            "  10. Parker, K. (2022). Title.",
            "  11. Smithson, J. (2023). Title.",
        ]);
        assert_eq!(
            right_aligned
                .iter()
                .filter_map(parse_first_author_surname)
                .collect::<Vec<_>>(),
            vec!["cleveland", "bandara", "parker", "smithson"]
        );

        // Relative `.` project root normalizes to `.` rather than an empty nonexistent path.
        assert_eq!(
            resolve_reference_entry_path(Path::new(""), Path::new(".")),
            PathBuf::from(".")
        );
        assert_eq!(
            resolve_reference_entry_path(Path::new("."), Path::new(".")),
            PathBuf::from(".")
        );
    }

    #[test]
    fn lexer_docstring_extraction_handles_concatenation_lambdas_and_deep_nesting() {
        let mut words = Vec::new();
        let flags = ReferenceExtractFlags {
            acronyms: true,
            surnames: true,
        };
        for src in [
            "\"Re\"\"ferences\\n----------\\nSmith, J. (2020). \\\"MSTL: A Model.\\\"\\n\"\n",
            "\"Ref\" \"\" \"erences\\n----------\\nParker, K. (2021).\\n\"\n",
            "\"Re\"\x0c\"ferences\\n----------\\nBandara, K. (2021).\\n\"\n",
            "def f() -> lambda: 1:\n    (\"Ref\"\n     \"erences\\n----------\\nCleveland, R. B. (1990).\\n\")\n",
        ] {
            collect_from_python_source(src, flags, &mut |w| words.push(w));
        }
        assert!(words.contains(&"smith".to_string()));
        assert!(words.contains(&"mstl".to_string()));
        assert!(words.contains(&"parker".to_string()));
        assert!(words.contains(&"bandara".to_string()));
        assert!(words.contains(&"cleveland".to_string()));

        // Deeply parenthesized docstrings and deeply chained expressions must never overflow the
        // stack during reference collection.
        let deep_parens = format!(
            "{}\"References\\n----------\\nSmith, J. (2020).\\n\"{}\n",
            "(".repeat(20_000),
            ")".repeat(20_000)
        );
        let chain = "1+".repeat(60_000);
        for snippet in [
            deep_parens,
            format!(
                "\"Re\"\"ferences\\n----------\\nSmith, J. (2020).\\n\"\ndef f(x={chain}1): pass\n"
            ),
            format!(
                "\"Re\"\"ferences\\n----------\\nSmith, J. (2020).\\n\"\ny = [{chain}1 for _ in z]\n"
            ),
            format!(
                "\"Re\"\"ferences\\n----------\\nSmith, J. (2020).\\n\"\ns = f\"{{{chain}1}}\"\n"
            ),
            format!(
                "\"Re\"\"ferences\\n----------\\nSmith, J. (2020).\\n\"\nx = {chain}1\ndef (\n"
            ),
        ] {
            let mut extracted = Vec::new();
            collect_from_python_source(&snippet, flags, &mut |w| extracted.push(w));
            assert_eq!(extracted, vec!["smith"]);
        }
    }

    #[test]
    fn shared_config_reference_init_does_not_deadlock_inside_rayon_pool() {
        let tmp = std::env::temp_dir().join(format!("xpx-ref-rayon-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).expect("create tmp");
        fs::write(
            tmp.join("a.py"),
            "\"Re\"\"ferences\\n----------\\nSmith, J. (2020).\\n\"\nsmith_rate = 1\n",
        )
        .expect("write a.py");
        fs::write(
            tmp.join("b.py"),
            "\"Referen\" \"ces\\n----------\\nParker, K. (2021).\\n\"\nparker_rate = 1\n",
        )
        .expect("write b.py");
        let cfg = Config::parse_xpx_toml(
            "[references]\nsurname-reference-paths = [\".\"]\n",
            &tmp,
            None,
        )
        .expect("valid config");
        let files_map = cfg.reference_python_files_map();
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .expect("build 1-thread pool");
        pool.install(|| {
            rayon::join(
                || cfg.init_references_with_sources_map(&files_map, &FxHashMap::default()),
                || {
                    let _ = cfg.collected_references();
                },
            );
        });
        let refs = cfg.collected_references();
        assert!(refs.matches_name("smith_rate"));
        assert!(refs.matches_name("parker_rate"));
        let _ = fs::remove_dir_all(&tmp);
    }
}
