use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use ignore::WalkBuilder;
use ignore::types::TypesBuilder;
use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
use ruff_python_ast::{Expr, ModModule, Stmt};
use ruff_python_parser::parse_module;
use rustc_hash::{FxHashMap, FxHashSet};
use unicode_normalization::UnicodeNormalization;

use crate::config::{Config, ReferencesConfig, resolve_existing_or_lexical};

/// Project-wide reference words and allowlists collected from `[tool.xpx.references]`.
#[derive(Debug, Default)]
pub struct CollectedReferences {
    source_words: FxHashSet<String>,
    max_long_word_len: usize,
    allowed_names: FxHashSet<String>,
}

impl CollectedReferences {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.source_words.is_empty()
    }

    #[must_use]
    pub fn matches_name(&self, raw: &str) -> bool {
        if self.source_words.is_empty() || raw.is_empty() {
            return false;
        }
        let lower_exact = raw.to_lowercase();
        if self.allowed_names.contains(&lower_exact) {
            return false;
        }

        let (words, raw_chunks) = split_identifier_words(raw);
        if words.is_empty() {
            return false;
        }
        if words.iter().any(|word| self.source_words.contains(word))
            || raw_chunks
                .iter()
                .any(|chunk| self.source_words.contains(chunk))
        {
            return true;
        }
        if words.len() < 2 || self.max_long_word_len < 6 {
            return false;
        }

        let mut joined = String::new();
        for start in 0..words.len() {
            joined.clear();
            joined.push_str(&words[start]);
            for word in &words[start + 1..] {
                joined.push_str(word);
                if joined.len() > self.max_long_word_len {
                    break;
                }
                if joined.len() >= 6 && self.source_words.contains(&joined) {
                    return true;
                }
            }
        }
        false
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
    let mut files: BTreeMap<PathBuf, ReferenceExtractFlags> = BTreeMap::new();
    for path in &references.title_acronym_paths {
        let resolved = resolve_reference_entry_path(project_root, path);
        for file in collect_reference_python_files(&resolved, config) {
            files.entry(file).or_default().acronyms = true;
        }
    }
    for path in &references.surname_reference_paths {
        let resolved = resolve_reference_entry_path(project_root, path);
        for file in collect_reference_python_files(&resolved, config) {
            files.entry(file).or_default().surnames = true;
        }
    }
    files
}

pub(crate) fn collect_references_with_parsed(
    project_root: &Path,
    references: &ReferencesConfig,
    config: &Config,
    pre_parsed: &FxHashMap<PathBuf, &ModModule>,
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
        .map(|name| name.trim().to_lowercase())
        .filter(|name| !name.is_empty())
        .collect();
    // Only single-token allowed names (without separators like `_` or `-`) exempt derived source
    // words; e.g. `allowed-names = ["box_cox"]` exempts the exact identifier `box_cox` without
    // globally disabling `banned-words = ["boxcox"]`.
    let allowed_single_words: FxHashSet<String> = references
        .allowed_names
        .iter()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty() && name.chars().all(char::is_alphanumeric))
        .map(normalize_identifier_word)
        .filter(|name| !name.is_empty())
        .collect();

    let mut source_words: FxHashSet<String> = FxHashSet::default();
    let mut insert_word = |word: String| {
        if !word.is_empty()
            && !allowed_names.contains(&word)
            && !allowed_single_words.contains(&word)
        {
            source_words.insert(word);
        }
    };

    for raw in &references.banned_words {
        insert_word(normalize_banned_word(raw));
    }

    if let Some(dir) = &references.surname_directory {
        let resolved_dir = resolve_reference_entry_path(project_root, dir);
        collect_surnames_from_directory(&resolved_dir, &mut insert_word);
    }

    if !references.title_acronym_paths.is_empty() || !references.surname_reference_paths.is_empty()
    {
        let mut files = reference_python_files_map(project_root, references, config);
        // Also support in-memory/virtual paths passed in `pre_parsed` that match a configured
        // reference path even when not present on disk.
        for path in pre_parsed.keys() {
            let mut flags = ReferenceExtractFlags::default();
            if path_in_configured_entries(project_root, &references.title_acronym_paths, path) {
                flags.acronyms = true;
            }
            if path_in_configured_entries(project_root, &references.surname_reference_paths, path) {
                flags.surnames = true;
            }
            if flags.acronyms || flags.surnames {
                let entry = files.entry(path.clone()).or_default();
                entry.acronyms |= flags.acronyms;
                entry.surnames |= flags.surnames;
            }
        }
        for (file, flags) in files {
            if let Some(module) = pre_parsed.get(&file) {
                collect_from_parsed_module(module, flags, &mut insert_word);
            } else {
                collect_from_python_file(&file, flags, &mut insert_word);
            }
        }
    }

    let max_long_word_len = source_words
        .iter()
        .filter(|word| word.len() >= 6)
        .map(String::len)
        .max()
        .unwrap_or(0);

    CollectedReferences {
        source_words,
        max_long_word_len,
        allowed_names,
    }
}

pub(crate) fn normalize_banned_word(raw: &str) -> String {
    normalize_identifier_word(raw.trim())
}

fn path_in_configured_entries(project_root: &Path, entries: &[PathBuf], candidate: &Path) -> bool {
    let candidate_key = canonical_or_lexical(candidate);
    entries.iter().any(|entry| {
        let resolved = resolve_reference_entry_path(project_root, entry);
        let entry_key = canonical_or_lexical(&resolved);
        candidate_key == entry_key || candidate_key.starts_with(&entry_key)
    })
}

fn resolve_reference_entry_path(project_root: &Path, entry: &Path) -> PathBuf {
    let joined = if entry.is_absolute() || project_root.as_os_str().is_empty() {
        entry.to_path_buf()
    } else {
        project_root.join(entry)
    };
    resolve_existing_or_lexical(&joined)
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
    let normalized;
    let name = if raw_name.is_ascii() {
        raw_name
    } else {
        normalized = raw_name.nfc().collect::<String>();
        &normalized
    };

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

struct DocstringCollector<'a> {
    docstrings: Vec<&'a str>,
}

impl<'a> DocstringCollector<'a> {
    fn record_body(&mut self, body: &'a [Stmt]) {
        if let Some(Stmt::Expr(expr_stmt)) = body.first()
            && let Expr::StringLiteral(doc) = expr_stmt.value.as_ref()
        {
            self.docstrings.push(doc.value.to_str());
        }
    }
}

impl<'a> StatementVisitor<'a> for DocstringCollector<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(func) => self.record_body(&func.body),
            Stmt::ClassDef(cls) => self.record_body(&cls.body),
            _ => {}
        }
        walk_stmt(self, stmt);
    }
}

fn collect_from_python_file(
    path: &Path,
    flags: ReferenceExtractFlags,
    insert: &mut impl FnMut(String),
) {
    let Ok(meta) = fs::metadata(path) else {
        return;
    };
    if meta.len() > u64::from(u32::MAX) {
        return;
    }
    let Ok(source) = fs::read_to_string(path) else {
        return;
    };
    if source.len() > u32::MAX as usize || !source.contains("References") {
        return;
    }
    let Ok(parsed) = parse_module(&source) else {
        return;
    };
    collect_from_parsed_module(parsed.syntax(), flags, insert);
}

fn collect_from_parsed_module(
    module: &ModModule,
    flags: ReferenceExtractFlags,
    insert: &mut impl FnMut(String),
) {
    let mut collector = DocstringCollector {
        docstrings: Vec::new(),
    };
    collector.record_body(&module.body);
    collector.visit_body(&module.body);

    for doc in collector.docstrings {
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
    let Some(base_indent) = lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| leading_indent(line))
        .min()
    else {
        return Vec::new();
    };

    let has_any_marker = lines
        .iter()
        .any(|line| starts_with_ref_marker(line.trim_start()));

    if has_any_marker {
        split_marked_entries(lines)
    } else {
        split_unmarked_entries(lines, base_indent)
    }
}

fn split_marked_entries(lines: &[&str]) -> Vec<ReferenceEntry> {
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
        if starts_with_ref_marker(trimmed) {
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
    if !has_consecutive_upper {
        return None;
    }
    // Reject titlecase + Roman numeral tokens such as `"Part-II:"` while allowing `"Auto-ARIMA:"`.
    if token.contains('-') {
        let mut has_non_roman_upper_seg = false;
        for seg in token.split('-') {
            let has_upper_pair = seg
                .as_bytes()
                .windows(2)
                .any(|w| w[0].is_ascii_uppercase() && w[1].is_ascii_uppercase());
            if has_upper_pair && !is_roman_numeral(seg) {
                has_non_roman_upper_seg = true;
            }
        }
        if !has_non_roman_upper_seg {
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

fn starts_with_numbered_prefix(trimmed: &str) -> Option<&str> {
    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0
        && let Some(rest) = trimmed[digits..].strip_prefix('.')
        && (rest.is_empty() || rest.starts_with([' ', '\t']))
    {
        return Some(rest.trim_start());
    }
    None
}

fn starts_with_ref_marker(trimmed: &str) -> bool {
    trimmed.starts_with(".. [")
        || trimmed.starts_with('[')
        || trimmed.starts_with("- ")
        || trimmed.starts_with("* ")
        || starts_with_numbered_prefix(trimmed).is_some()
}

fn strip_ref_prefix(mut s: &str) -> &str {
    if let Some(rest) = s.strip_prefix("..") {
        s = rest.trim_start();
    }
    if s.starts_with('[')
        && let Some(end) = s.find(']')
    {
        s = s[end + 1..].trim_start();
    } else if let Some(rest) = s.strip_prefix("- ").or_else(|| s.strip_prefix("* ")) {
        s = rest.trim_start();
    } else if let Some(rest) = starts_with_numbered_prefix(s) {
        s = rest;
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

fn starts_with_parenthesized_year(s: &str) -> bool {
    s.strip_prefix('(').is_some_and(is_year_4_digits)
}

fn after_comma_is_author_continuation(after_comma: &str, full_entry: &str, marked: bool) -> bool {
    let rest = after_comma.trim_start();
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
    // `Smith, John (2020)` or `R. B. Cleveland, W. S. Cleveland (1990)` (first author followed
    // by second author with initials or given+surname + bibliography year).
    let tok_clean = first_tok.trim_end_matches([',', '.']);
    if !is_capitalized_name_word(tok_clean) {
        return false;
    }
    if marked || contains_bibliography_year(full_entry) {
        // Accept if followed by parenthesized year, `et al.`, `and`, `&`, initial, or another
        // capitalized name (e.g. `Kasun Bandara, Rob J. Hyndman (2021)`).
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

fn has_valid_author_tail(after: &str, full_entry: &str, marked: bool) -> bool {
    if let Some(after_comma) = after.strip_prefix(',') {
        return after_comma_is_author_continuation(after_comma, full_entry, marked);
    }
    if !after.starts_with([' ', '\t']) {
        return false;
    }
    let rest = after.trim_start();
    if starts_with_parenthesized_year(rest) || rest.starts_with("et al.") {
        return true;
    }
    // Trailing initials after surname, e.g. `Hyndman R.J., Koehler A. (2006)`.
    if let Some((tok, _)) = split_first_token(rest)
        && is_initial_token(tok)
    {
        return true;
    }
    // `Smith and Jones (2020)` / `Box & Jenkins (1976)`: require capitalized co-author and a year.
    if let Some(coauthor) = rest
        .strip_prefix("and ")
        .or_else(|| rest.strip_prefix("& "))
    {
        let coauthor = skip_nobiliary_particles(skip_leading_initials(coauthor.trim_start()));
        let first_word = coauthor
            .split(|c: char| !c.is_alphabetic() && !matches!(c, '-' | '\'' | '\u{2019}'))
            .next()
            .unwrap_or("");
        return is_capitalized_name_word(first_word)
            && (marked || contains_bibliography_year(full_entry));
    }
    false
}

fn parse_first_author_surname(entry: &ReferenceEntry) -> Option<String> {
    let normalized;
    let text = if entry.text.is_ascii() {
        entry.text.as_str()
    } else {
        normalized = entry.text.nfc().collect::<String>();
        &normalized
    };

    let after_initials = skip_leading_initials(text);
    let rest = skip_nobiliary_particles(after_initials);
    let first_ch = rest.chars().next()?;
    if !first_ch.is_uppercase() {
        return None;
    }
    let end = rest
        .char_indices()
        .find(|&(_, ch)| !ch.is_alphabetic() && !matches!(ch, '-' | '\'' | '\u{2019}'))
        .map_or(rest.len(), |(idx, _)| idx);
    let first_word = &rest[..end];
    if is_non_surname_lead(first_word) {
        return None;
    }

    let after_first = &rest[end..];
    if has_valid_author_tail(after_first, text, entry.marked) {
        let folded = fold_ascii_letters(first_word);
        return (folded.len() >= 4).then_some(folded);
    }

    // Handle `Given [Middle/Initial] Surname, ...` or `Given [Middle/Initial] Surname (2020)`
    // such as `Kasun Bandara, Rob J. Hyndman (2021)`.
    if after_first.starts_with([' ', '\t']) {
        let mut cursor = after_first.trim_start();
        let mut candidate: Option<(&str, &str)> = None;
        for _ in 0..3 {
            cursor = skip_leading_initials(cursor);
            cursor = skip_nobiliary_particles(cursor);
            let word_end = cursor
                .char_indices()
                .find(|&(_, ch)| !ch.is_alphabetic() && !matches!(ch, '-' | '\'' | '\u{2019}'))
                .map_or(cursor.len(), |(idx, _)| idx);
            if word_end == 0 {
                break;
            }
            let word = &cursor[..word_end];
            if !is_capitalized_name_word(word) || is_non_surname_lead(word) {
                break;
            }
            let tail = &cursor[word_end..];
            if has_valid_author_tail(tail, text, entry.marked) {
                candidate = Some((word, tail));
                break;
            }
            if tail.starts_with([' ', '\t']) {
                cursor = tail.trim_start();
            } else {
                break;
            }
        }
        if let Some((surname, _)) = candidate {
            let folded = fold_ascii_letters(surname);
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

/// Split an identifier or `Literal` option into normalized words (splitting `snake_case`, `camelCase`,
/// and letter/digit transitions) alongside unsplit alphanumeric chunks (so digit-containing source
/// words such as `x13` still match `x13_adjust`).
fn split_identifier_words(raw: &str) -> (Vec<String>, Vec<String>) {
    let mut words = Vec::new();
    let mut raw_chunks = Vec::new();
    for chunk in raw.split(|c: char| !c.is_alphanumeric()) {
        if chunk.is_empty() {
            continue;
        }
        let chars: Vec<(usize, char)> = chunk.char_indices().collect();
        let mut camel_start = 0usize;
        for idx in 1..chars.len() {
            let prev = chars[idx - 1].1;
            let curr = chars[idx].1;
            let next = chars.get(idx + 1).map(|&(_, c)| c);
            let camel_split = (curr.is_uppercase() && (prev.is_lowercase() || prev.is_numeric()))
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
            r#".. [5] Hyndman (2021). "Forecasting: Principles and Practice.""#,
            r#".. [6] Anon (2022). "Part-II: Not an acronym.""#,
        ]);
        let mut acronyms = Vec::new();
        for entry in &entries {
            extract_title_acronyms(entry, &mut |w| acronyms.push(w));
        }
        assert_eq!(acronyms, vec!["mstl", "xgboost", "autoarima"]);

        // Marked section with multiline `.. [1]`, NFD accents, and common author formats.
        let marked_entries = split_reference_entries(&[
            "See the following references:",
            ".. [1]",
            "   Mu\u{0308}ller, A., & Lee, B. (2019). \"MSTL: A model.\"",
            "   Journal of Statistics, 10(2), 1-20.",
            ".. [2] R.B. Cleveland, W.S. Cleveland (1990). \"STL: ...\"",
            ".. [3] Hyndman R.J., Koehler A. (2006). \"Another look.\"",
            ".. [4] J.-P. Bouchaud (2003). \"Theory.\"",
            ".. [5] Kasun Bandara, Rob J. Hyndman (2021). \"MSTL: ...\"",
            ".. [6] van der Waals, J. D. (1873). \"Continuity.\"",
            ".. [7] Lee, K. (2020). \"Short surname.\"",
            "  8. Smith, J. (2020). \"Indented numbered.\"",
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
                "smith"
            ]
        );

        // Unmarked section rejects wrapped journal/publisher/prose lines.
        let unmarked_entries = split_reference_entries(&[
            r#"Smith (2020). "MSTL: A seasonal model.""#,
            "Forecasting, 37(4), 1748-1764.",
            "Springer, New York.",
            "Statistics and Computing.",
            "Statistics and Computing, 10(2), 1-20.",
            "Retrieved 2021 from the web.",
            "However, we adapt Smith (2020).",
        ]);
        let unmarked_surnames: Vec<String> = unmarked_entries
            .iter()
            .filter_map(parse_first_author_surname)
            .collect();
        assert_eq!(unmarked_surnames, vec!["smith"]);

        // Identifier word splitting preserves non-ASCII base letters and splits digits cleanly.
        let (words, raw_chunks) = split_identifier_words("getMSTLWindow_hynd_man2");
        assert_eq!(words, vec!["get", "mstl", "window", "hynd", "man", "2"]);
        assert_eq!(raw_chunks, vec!["man2"]);
        let (accented, _) = split_identifier_words("MüllerFit");
        assert_eq!(accented, vec!["muller", "fit"]);
        let (greek, _) = split_identifier_words("webelβ");
        assert_eq!(greek, vec!["webelβ"]);
    }
}
