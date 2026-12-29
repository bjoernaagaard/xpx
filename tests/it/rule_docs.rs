use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use serde::Deserialize;
use xpx::registry::{FixSafety, META_RULES, RuleSet, all_rules};

const RAW_RULE_DOCS_JSON: &str = include_str!("../../assets/rule-docs.json");

#[derive(Debug, Deserialize)]
struct RuleExample {
    before: String,
    after: String,
}

#[derive(Debug, Deserialize)]
struct RuleDoc {
    explanation: String,
    examples: Vec<RuleExample>,
}

fn load_rule_docs() -> BTreeMap<String, RuleDoc> {
    serde_json::from_str(RAW_RULE_DOCS_JSON).expect("assets/rule-docs.json must be valid JSON")
}

fn contains_ascii_word(haystack_lower: &str, needle_lower: &str) -> bool {
    let bytes = haystack_lower.as_bytes();
    let needle_len = needle_lower.len();
    let mut start = 0;
    while let Some(pos) = haystack_lower[start..].find(needle_lower) {
        let abs = start + pos;
        let left_ok = abs == 0 || !bytes[abs - 1].is_ascii_alphanumeric();
        let right = abs + needle_len;
        let right_ok = right == bytes.len() || !bytes[right].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

fn contains_corpus_report_count(haystack_lower: &str) -> bool {
    // Detect patterns like "61 reports on" or "21 reports in".
    let bytes = haystack_lower.as_bytes();
    let mut start = 0;
    while let Some(pos) = haystack_lower[start..].find(" reports ") {
        let abs = start + pos;
        let prefix = &bytes[..abs];
        if let Some(&last) = prefix.last()
            && last.is_ascii_digit()
        {
            let tail = &haystack_lower[abs + " reports ".len()..];
            if tail.starts_with("on ") || tail.starts_with("in ") {
                return true;
            }
        }
        start = abs + 1;
    }
    false
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn find_unknown_xpx_cli_subcommand(text: &str) -> Option<String> {
    let mut start = 0;
    while let Some(pos) = text[start..].find("`xpx ") {
        let cmd_start = start + pos + "`xpx ".len();
        let rest = &text[cmd_start..];
        let subcmd: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if !subcmd.is_empty() && !matches!(subcmd.as_str(), "check" | "rules" | "rule" | "policy") {
            return Some(format!("`xpx {subcmd}`"));
        }
        start = cmd_start;
    }
    None
}

fn contains_relative_md_link(text: &str) -> bool {
    let mut start = 0;
    while let Some(pos) = text[start..].find("](") {
        let link_start = start + pos + 2;
        if let Some(end_rel) = text[link_start..].find(')') {
            let target = &text[link_start..link_start + end_rel];
            if !target.starts_with("http://")
                && !target.starts_with("https://")
                && target.split('#').next().is_some_and(|p| {
                    Path::new(p)
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
                })
            {
                return true;
            }
            start = link_start + end_rel + 1;
        } else {
            break;
        }
    }
    false
}

#[test]
fn every_discoverable_rule_and_prefilled_entry_has_non_empty_explanation_and_example() {
    let docs = load_rule_docs();

    // 1. Check against the live registry (`all_rules()` + `META_RULES`).
    let mut expected_ids: Vec<&'static str> = all_rules()
        .iter()
        .chain(META_RULES.iter())
        .map(|rule| rule.id)
        .collect();
    expected_ids.sort_unstable();

    // 2. Also cross-check against `xpx rules --format json` CLI output.
    let bin = env!("CARGO_BIN_EXE_xpx");
    let rules_out = Command::new(bin)
        .args(["rules", "--format", "json"])
        .output()
        .expect("run xpx rules --format json");
    assert_eq!(rules_out.status.code(), Some(0));
    let cli_rules: Vec<serde_json::Value> =
        serde_json::from_slice(&rules_out.stdout).expect("valid rules json");
    assert_eq!(cli_rules.len(), expected_ids.len());

    // `xpx rules --format json` stays compact and does not embed full explanations.
    assert!(
        cli_rules
            .iter()
            .all(|entry| entry.get("explanation").is_none() && entry.get("examples").is_none()),
        "xpx rules --format json should remain concise"
    );

    let mut missing = Vec::new();
    for rule_id in &expected_ids {
        match docs.get(*rule_id) {
            Some(doc)
                if !doc.explanation.trim().is_empty()
                    && !doc.examples.is_empty()
                    && doc
                        .examples
                        .iter()
                        .all(|ex| !ex.before.trim().is_empty() && !ex.after.trim().is_empty()) => {}
            _ => missing.push(*rule_id),
        }
    }
    assert!(
        missing.is_empty(),
        "discoverable rules missing explanation or example in assets/rule-docs.json: {missing:?}"
    );

    // 3. Every pre-filled entry in assets/rule-docs.json (including unported fact_gated rules)
    // must also be valid, non-empty, and parse cleanly as Python (except directory-tree examples).
    assert!(
        docs.len() >= 697,
        "expected at least 697 rule doc entries (606 baseline + 91 pre-filled fact_gated), got {}",
        docs.len()
    );
    let empty_rules = RuleSet::from_optional_selectors(Some(&[]), &[]).expect("empty rule set");
    for (rule_id, doc) in &docs {
        assert!(
            !doc.explanation.trim().is_empty(),
            "{rule_id} has empty explanation"
        );
        assert!(!doc.examples.is_empty(), "{rule_id} has no examples");
        for example in &doc.examples {
            assert!(
                !example.before.trim().is_empty(),
                "{rule_id} has empty example.before"
            );
            assert!(
                !example.after.trim().is_empty(),
                "{rule_id} has empty example.after"
            );
            if rule_id != "python/vague-module-name" {
                let before_res =
                    xpx::check_source(&example.before, Path::new("example.py"), &empty_rules);
                assert!(
                    before_res.syntax_error.is_none(),
                    "{rule_id} example.before has invalid Python syntax: {:?}\n{}",
                    before_res.syntax_error,
                    example.before
                );
                let after_res =
                    xpx::check_source(&example.after, Path::new("example.py"), &empty_rules);
                assert!(
                    after_res.syntax_error.is_none(),
                    "{rule_id} example.after has invalid Python syntax: {:?}\n{}",
                    after_res.syntax_error,
                    example.after
                );
            }
        }
    }
}

#[test]
fn rule_docs_contain_no_legacy_xpd_mcp_private_or_corpus_audit_artifacts() {
    let docs = load_rule_docs();

    let forbidden_words = ["xpd", "xpo", "xpv", "mcp", "uvx"];
    let forbidden_substrings = [
        "fix_plan",
        "legacy_fix_plan",
        "fix_apply_plan",
        "fixplan",
        "fix plan",
        "review plan",
        "--plan",
        "--apply-plan",
        "refactor brief",
        "parameterized fix",
        "replace-node",
        "inject-call-arg",
        "choose-kwarg-enum",
        "ast-grep",
        "recipe/",
        "$splitter",
        "dynd/",
        "scikit-com",
        "curated-rules",
        "held-back",
        "held back",
        "recall was",
        "public code",
        "public files",
        "initial corpus",
        "no longer on disk",
        "two sets of code",
        "neither set of code",
        "pack's sample file",
        "| reports |",
        "saved rerun",
        "readers called",
        "reader a ",
        "reader b ",
        "neither reader",
        "wrong advice",
        "labelled reports",
        "document carries",
        "documents carries",
        "documents have no",
        "two documents",
        "`conformalize` document",
        "skips the document",
        "samples/",
        "safe-numeric",
        "since: \"",
        "reads only the installed",
        "skipped on scipy older",
        "skipped on an older",
        "table after the example",
        "diff above",
        "record it as a gap",
        "```diff lang=",
    ];

    let mut violations = Vec::new();
    for (rule_id, doc) in &docs {
        let mut combined = String::from(&doc.explanation);
        for ex in &doc.examples {
            combined.push('\n');
            combined.push_str(&ex.before);
            combined.push('\n');
            combined.push_str(&ex.after);
        }
        let normalized = collapse_whitespace(&combined).to_ascii_lowercase();

        for word in forbidden_words {
            if contains_ascii_word(&normalized, word) {
                violations.push(format!("{rule_id}: contains forbidden word `{word}`"));
            }
        }
        for sub in forbidden_substrings {
            if normalized.contains(sub) {
                violations.push(format!("{rule_id}: contains forbidden substring `{sub}`"));
            }
        }
        if let Some(unknown_cmd) = find_unknown_xpx_cli_subcommand(&doc.explanation) {
            violations.push(format!(
                "{rule_id}: contains nonexistent CLI command {unknown_cmd}"
            ));
        }
        if contains_corpus_report_count(&normalized) {
            violations.push(format!("{rule_id}: contains corpus report count"));
        }
        if contains_relative_md_link(&doc.explanation) {
            violations.push(format!("{rule_id}: contains relative .md link"));
        }
    }

    assert!(
        violations.is_empty(),
        "sanitization violations found in assets/rule-docs.json:\n{}",
        violations.join("\n")
    );
}

#[test]
fn rule_docs_prose_does_not_contradict_runtime_fix_safety() {
    let docs = load_rule_docs();
    let mut contradictions = Vec::new();

    for rule in all_rules().iter().chain(META_RULES.iter()) {
        let Some(doc) = docs.get(rule.id) else {
            continue;
        };
        let normalized = collapse_whitespace(&doc.explanation).to_ascii_lowercase();
        match rule.fix_safety {
            FixSafety::Unsafe => {
                if normalized.contains("the fix is safe")
                    || normalized.contains("the fixes are safe")
                    || normalized.contains("the safe fix")
                    || normalized.contains("keyword is safe")
                    || normalized.contains("the rule has no fix")
                    || normalized.contains("the rule has no direct fix")
                    || (normalized.contains("`xpx check --fix`")
                        && !normalized.contains("`xpx check --fix --unsafe-fixes`"))
                {
                    contradictions.push(format!(
                        "{}: fix_safety=unsafe but explanation contradicts unsafe autofix",
                        rule.id
                    ));
                }
            }
            FixSafety::None => {
                if normalized.contains("`xpx check --fix")
                    || normalized.contains("an unsafe fix run")
                {
                    contradictions.push(format!(
                        "{}: fix_safety=none but explanation mentions an autofix run",
                        rule.id
                    ));
                }
            }
            FixSafety::Safe | FixSafety::Mixed => {
                if normalized.contains("the rule has no fix")
                    || normalized.contains("the rule has no direct fix")
                {
                    contradictions.push(format!(
                        "{}: fix_safety={:?} but explanation claims rule has no fix",
                        rule.id, rule.fix_safety
                    ));
                }
            }
        }
    }

    assert!(
        contradictions.is_empty(),
        "fix safety contradictions:\n{}",
        contradictions.join("\n")
    );
}

fn run_rule_json(bin: &str, rule_id: &str) -> serde_json::Value {
    let out = Command::new(bin)
        .args(["rule", rule_id, "--format", "json"])
        .output()
        .expect("run xpx rule --format json");
    assert_eq!(out.status.code(), Some(0), "rule {rule_id} failed");
    serde_json::from_slice(&out.stdout).expect("valid rule json")
}

fn assert_non_empty_examples(detail: &serde_json::Value) {
    let examples = detail["examples"].as_array().expect("examples array");
    assert_ne!(examples.len(), 0, "expected examples in {detail}");
    for ex in examples {
        assert!(ex["before"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(ex["after"].as_str().is_some_and(|s| !s.is_empty()));
    }
}

#[test]
fn cli_rule_command_renders_terminal_and_additive_json_for_all_categories() {
    let bin = env!("CARGO_BIN_EXE_xpx");

    // 1. Version-gated override rule (`arch/reindex-is-default`, FixSafety::Unsafe)
    let text_out = Command::new(bin)
        .args(["rule", "arch/reindex-is-default"])
        .output()
        .expect("run xpx rule arch/reindex-is-default");
    assert_eq!(text_out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&text_out.stdout);
    for expected in [
        "id:             arch/reindex-is-default",
        "fix-safety:     unsafe",
        "## Fix",
        "--unsafe-fixes",
        "## Explanation",
        "## Example",
        "Before:",
        "After:",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
    }

    let detail = run_rule_json(bin, "arch/reindex-is-default");
    assert_eq!(detail["id"], "arch/reindex-is-default");
    assert_eq!(detail["pack"], "arch");
    assert_eq!(detail["name"], "reindex-is-default");
    assert_eq!(detail["severity"], "warning");
    assert_eq!(detail["fix_safety"], "unsafe");
    assert_eq!(detail["fixable"], true);
    assert_eq!(detail["tier"], "pure");
    assert_eq!(detail["requires_types"], false);
    assert!(detail["summary"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(
        detail["fix_advice"]
            .as_str()
            .is_some_and(|s| s.contains("--unsafe-fixes")),
        "{detail}"
    );
    assert!(
        detail["explanation"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && !s.to_ascii_lowercase().contains("xpd")),
        "{detail}"
    );
    assert_non_empty_examples(&detail);

    // 2. Meta rule (`xpx/unused-suppression`, FixSafety::None)
    let meta = run_rule_json(bin, "xpx/unused-suppression");
    assert_eq!(meta["id"], "xpx/unused-suppression");
    assert_eq!(meta["pack"], "xpx");
    assert_eq!(meta["fix_safety"], "none");
    assert_eq!(meta["fixable"], false);
    assert!(
        meta["fix_advice"]
            .as_str()
            .is_some_and(|s| s.contains("No automatic fix")),
        "{meta}"
    );
    assert!(
        meta["explanation"]
            .as_str()
            .is_some_and(|s| s.contains("# xpx: ignore"))
    );
    assert_non_empty_examples(&meta);

    // 3. Promoted fact_gated rule (`cvxpy/implicit-reshape-order`, FixSafety::Mixed)
    let promoted = run_rule_json(bin, "cvxpy/implicit-reshape-order");
    assert_eq!(promoted["id"], "cvxpy/implicit-reshape-order");
    assert_eq!(promoted["fix_safety"], "mixed");
    assert!(
        promoted["fix_advice"]
            .as_str()
            .is_some_and(|s| s.contains("Safe and unsafe")),
        "{promoted}"
    );
    assert!(
        promoted["explanation"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "{promoted}"
    );
    assert_non_empty_examples(&promoted);

    // 4. Safe rule (`dspy/deprecated-field-args`, FixSafety::Safe)
    let safe = run_rule_json(bin, "dspy/deprecated-field-args");
    assert_eq!(safe["fix_safety"], "safe");
    assert!(
        safe["fix_advice"]
            .as_str()
            .is_some_and(|s| s.contains("Safe autofix") && !s.contains("--unsafe-fixes")),
        "{safe}"
    );
    assert_non_empty_examples(&safe);
}
