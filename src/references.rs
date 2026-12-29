//! Explicit banned-word matching for `python/source-derived-name`.

use rustc_hash::FxHashSet;

use crate::config::ReferencesConfig;

/// Normalized banned words and allowlists compiled from `[references]` / `[tool.xpx.references]`.
#[derive(Debug, Default, Clone)]
pub struct CollectedReferences {
    banned_words: FxHashSet<String>,
    long_words: Vec<String>,
    allowed_names: FxHashSet<String>,
}

impl CollectedReferences {
    #[must_use]
    pub fn from_config(references: &ReferencesConfig) -> Self {
        let allowed_names: FxHashSet<String> = references
            .allowed_names
            .iter()
            .map(|name| name.trim().to_lowercase())
            .filter(|name| !name.is_empty())
            .collect();

        // Only single-token allowed names (without separators like `_` or `-`) exempt matching
        // banned words globally; e.g. `allowed-names = ["box_cox"]` exempts the exact identifier
        // `box_cox` without disabling `banned-words = ["boxcox"]`.
        let allowed_single_words: FxHashSet<String> = references
            .allowed_names
            .iter()
            .map(|name| name.trim())
            .filter(|name| !name.is_empty() && name.chars().all(char::is_alphanumeric))
            .map(normalize_identifier_word)
            .filter(|name| !name.is_empty())
            .collect();

        let mut banned_words = FxHashSet::default();
        for raw in &references.banned_words {
            let word = normalize_banned_word(raw);
            if !word.is_empty()
                && !allowed_names.contains(&word)
                && !allowed_single_words.contains(&word)
            {
                banned_words.insert(word);
            }
        }

        let mut long_words: Vec<String> = banned_words
            .iter()
            .filter(|w| w.chars().count() >= 6)
            .cloned()
            .collect();
        long_words.sort_unstable();

        Self {
            banned_words,
            long_words,
            allowed_names,
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.banned_words.is_empty()
    }

    #[must_use]
    pub fn matches_name(&self, raw: &str) -> bool {
        if self.banned_words.is_empty() || raw.is_empty() {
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
        if words.iter().any(|word| self.banned_words.contains(word))
            || raw_chunks
                .iter()
                .any(|chunk| self.banned_words.contains(chunk))
        {
            return true;
        }
        matches_joined_words(&self.long_words, &words)
    }
}

fn matches_joined_words(long_words: &[String], words: &[String]) -> bool {
    if long_words.is_empty() || words.len() < 2 {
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

    long_words.iter().any(|needle| {
        let mut offset = 0;
        while let Some(pos) = joined[offset..].find(needle.as_str()) {
            let start = offset + pos;
            let end = start + needle.len();
            if matches!(
                (word_idx_at[start], word_idx_at[end]),
                (Some(start_idx), Some(end_idx)) if end_idx >= start_idx + 2
            ) {
                return true;
            }
            let Some(ch) = joined[start..].chars().next() else {
                break;
            };
            offset = start + ch.len_utf8();
        }
        false
    })
}

pub(crate) fn normalize_banned_word(raw: &str) -> String {
    normalize_identifier_word(raw.trim())
}

fn normalize_identifier_word(input: &str) -> String {
    if input.is_ascii() {
        input
            .bytes()
            .filter(u8::is_ascii_alphanumeric)
            .map(|b| b.to_ascii_lowercase() as char)
            .collect()
    } else {
        input
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    }
}

/// Split an identifier or `Literal` option into normalized words (splitting `snake_case`,
/// `camelCase`, and letter/digit transitions) alongside unsplit alphanumeric chunks (so
/// digit-containing words such as `x13`, `h2o`, and `n4sid` match `H2O_FRAME` and `N4SIDModel`).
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
    fn matches_banned_words_camel_snake_digits_and_allowlist() {
        let refs = CollectedReferences::from_config(&ReferencesConfig {
            banned_words: vec![
                "boxcox".to_string(),
                "h2o".to_string(),
                "hyndman".to_string(),
            ],
            allowed_names: vec!["box_cox".to_string(), "hyndman".to_string()],
            ..ReferencesConfig::default()
        });
        assert!(refs.matches_name("box_cox_transform"));
        assert!(refs.matches_name("BoxCoxModel"));
        assert!(!refs.matches_name("box_cox"));
        assert!(refs.matches_name("H2O_FRAME"));
        assert!(!refs.matches_name("hyndman_method"));
    }
}
