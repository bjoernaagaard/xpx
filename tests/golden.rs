use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use ruff_diagnostics::Applicability;
use xpx::diagnostic::apply_fixes;
use xpx::registry::{ALL_RULES, FixSafety, Pack, RuleSet};

/// Explicit allowlist for curated rules that genuinely have no `# xpd:` marker in their own pack's
/// sample files (verified in `curated-rules/samples`). Add an entry here only when confirmed absent.
const RULES_WITHOUT_POSITIVE_MARKERS: &[&str] = &[];

fn curated_rules_root() -> PathBuf {
    std::env::var_os("XPX_CURATED_RULES_DIR").map_or_else(
        || PathBuf::from("/home/bsa/Code/curated-rules"),
        PathBuf::from,
    )
}

/// Extract `(line_number, full_rule_id)` multiset counts from `# xpd: <id>[, <id>...]` comments.
fn parse_expected_markers(
    source: &str,
    sample_pack: Pack,
    registered_by_pack: &BTreeMap<Pack, BTreeMap<&str, &str>>,
) -> BTreeMap<(usize, String), usize> {
    let mut expected = BTreeMap::new();
    let Some(pack_rules) = registered_by_pack.get(&sample_pack) else {
        return expected;
    };
    for (idx, line) in source.lines().enumerate() {
        let Some((_, rest)) = line.split_once("# xpd:") else {
            continue;
        };
        let payload = rest.split('#').next().unwrap_or(rest);
        let line_no = idx + 1;
        for raw_id in payload.split(',') {
            let token = raw_id.trim();
            let resolved = if let Some(&full_id) = pack_rules.get(token) {
                Some(full_id)
            } else {
                ALL_RULES.iter().find(|r| r.id == token).map(|r| r.id)
            };
            if let Some(full_id) = resolved {
                *expected.entry((line_no, full_id.to_string())).or_insert(0) += 1;
            }
        }
    }
    expected
}

fn collect_pack_samples(samples_root: &Path, pack: Pack) -> Vec<PathBuf> {
    let pack_dir = samples_root.join(pack.as_str());
    if pack_dir.is_dir() {
        xpx::collect_python_files(&[pack_dir]).expect("failed to collect pack samples")
    } else {
        Vec::new()
    }
}

fn apply_fixes_to_fixpoint(
    initial: &str,
    path: &Path,
    rule_set: &RuleSet,
    include_unsafe: bool,
) -> (String, usize) {
    let mut current = initial.to_string();
    let mut total = 0;
    for _ in 0..10 {
        let res = xpx::check_source(&current, path, rule_set);
        assert!(
            res.syntax_error.is_none(),
            "autofix produced invalid Python in {}: {:?}",
            path.display(),
            res.syntax_error
        );
        let (updated, applied) = apply_fixes(&current, &res.diagnostics, include_unsafe);
        if applied == 0 || updated == current {
            break;
        }
        current = updated;
        total += applied;
    }
    (current, total)
}

#[test]
fn golden_samples_match_registered_rules() {
    let root = curated_rules_root();
    let samples_root = root.join("samples");
    if !samples_root.is_dir() {
        assert!(
            std::env::var_os("XPX_REQUIRE_GOLDEN").is_none(),
            "curated-rules samples directory not found at {}",
            samples_root.display()
        );
        eprintln!(
            "skipping golden_samples_match_registered_rules: {} not found",
            samples_root.display()
        );
        return;
    }

    let mut registered_by_pack: BTreeMap<Pack, BTreeMap<&str, &str>> = BTreeMap::new();
    for rule in ALL_RULES {
        registered_by_pack
            .entry(rule.pack)
            .or_default()
            .insert(rule.name, rule.id);
    }

    let rule_set = RuleSet::default();
    let mut hits_per_rule: BTreeMap<&str, usize> = ALL_RULES.iter().map(|r| (r.id, 0)).collect();
    let mut failures = Vec::new();

    for &pack in registered_by_pack.keys() {
        let sample_files = collect_pack_samples(&samples_root, pack);
        assert!(
            !sample_files.is_empty(),
            "no golden sample files found for pack `{}`",
            pack.as_str()
        );

        for path in &sample_files {
            let source = fs::read_to_string(path).expect("failed to read golden sample");
            let expected = parse_expected_markers(&source, pack, &registered_by_pack);

            let result = xpx::check_source(&source, path, &rule_set);
            assert!(
                result.syntax_error.is_none(),
                "unexpected syntax error in {}: {:?}",
                path.display(),
                result.syntax_error
            );

            let mut actual: BTreeMap<(usize, String), usize> = BTreeMap::new();
            for diag in &result.diagnostics {
                if let Some(fix) = &diag.fix {
                    let allowed = matches!(
                        (diag.rule.fix_safety, fix.applicability()),
                        (FixSafety::Safe, Applicability::Safe)
                            | (FixSafety::Unsafe, Applicability::Unsafe)
                            | (
                                FixSafety::Mixed,
                                Applicability::Safe | Applicability::Unsafe
                            )
                    );
                    if !allowed {
                        failures.push(format!(
                            "{}:{}: rule `{}` declared fix_safety={:?} but emitted {:?}",
                            path.display(),
                            diag.location.line.get(),
                            diag.rule.id,
                            diag.rule.fix_safety,
                            fix.applicability()
                        ));
                    }
                }
                if diag.rule.pack == pack {
                    *hits_per_rule.entry(diag.rule.id).or_insert(0) += 1;
                    *actual
                        .entry((diag.location.line.get(), diag.rule.id.to_string()))
                        .or_insert(0) += 1;
                }
            }

            if expected != actual {
                let rel = path.strip_prefix(&samples_root).unwrap_or(path);
                let mut lines = Vec::new();
                for (key, exp_count) in &expected {
                    let act_count = actual.get(key).copied().unwrap_or(0);
                    if act_count < *exp_count {
                        lines.push(format!(
                            "  missing line {} `{}` (expected {}, got {})",
                            key.0, key.1, exp_count, act_count
                        ));
                    }
                }
                for (key, act_count) in &actual {
                    let exp_count = expected.get(key).copied().unwrap_or(0);
                    if act_count > &exp_count {
                        lines.push(format!(
                            "  unexpected line {} `{}` (expected {}, got {})",
                            key.0, key.1, exp_count, act_count
                        ));
                    }
                }
                failures.push(format!("{}:\n{}", rel.display(), lines.join("\n")));
            }
        }
    }

    for (rule_id, count) in hits_per_rule {
        if count == 0 && !RULES_WITHOUT_POSITIVE_MARKERS.contains(&rule_id) {
            failures.push(format!(
                "rule `{rule_id}` had 0 positive golden hits (add sample coverage or allowlist)"
            ));
        }
    }

    assert!(
        failures.is_empty(),
        "Golden test mismatches:\n\n{}",
        failures.join("\n\n")
    );
}

#[test]
fn autofixes_produce_valid_python_and_safe_fixes_clear_diagnostics() {
    let root = curated_rules_root();
    let samples_root = root.join("samples");
    if !samples_root.is_dir() {
        assert!(
            std::env::var_os("XPX_REQUIRE_GOLDEN").is_none(),
            "curated-rules samples directory not found at {}",
            samples_root.display()
        );
        return;
    }

    let active_packs: BTreeSet<Pack> = ALL_RULES.iter().map(|r| r.pack).collect();
    let rule_set = RuleSet::default();
    let mut safe_rules_exercised: BTreeSet<&str> = BTreeSet::new();

    for pack in active_packs {
        for path in collect_pack_samples(&samples_root, pack) {
            let source = fs::read_to_string(&path).expect("failed to read sample");
            let initial = xpx::check_source(&source, &path, &rule_set);
            for diag in &initial.diagnostics {
                if diag
                    .fix
                    .as_ref()
                    .is_some_and(|f| f.applicability().is_safe())
                {
                    safe_rules_exercised.insert(diag.rule.id);
                }
            }

            let (safe_fixed, safe_applied) =
                apply_fixes_to_fixpoint(&source, &path, &rule_set, false);
            if safe_applied > 0 {
                let after = xpx::check_source(&safe_fixed, &path, &rule_set);
                assert!(
                    after.syntax_error.is_none(),
                    "safe autofix produced invalid Python in {}: {:?}",
                    path.display(),
                    after.syntax_error
                );
                let remaining_safe: Vec<_> = after
                    .diagnostics
                    .iter()
                    .filter(|d| d.fix.as_ref().is_some_and(|f| f.applicability().is_safe()))
                    .collect();
                assert!(
                    remaining_safe.is_empty(),
                    "safe autofix did not clear fixable safe diagnostics in {}: {:?}",
                    path.display(),
                    remaining_safe
                );
            }

            let (all_fixed, all_applied) = apply_fixes_to_fixpoint(&source, &path, &rule_set, true);
            if all_applied > 0 {
                let after_all = xpx::check_source(&all_fixed, &path, &rule_set);
                assert!(
                    after_all.syntax_error.is_none(),
                    "unsafe autofix produced invalid Python in {}: {:?}",
                    path.display(),
                    after_all.syntax_error
                );
            }
        }
    }

    for rule in ALL_RULES.iter().filter(|r| r.fix_safety == FixSafety::Safe) {
        assert!(
            safe_rules_exercised.contains(rule.id),
            "safe rule `{}` was never exercised by golden autofix verification",
            rule.id
        );
    }
}
