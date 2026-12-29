use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use ruff_diagnostics::Applicability;
use serde::Deserialize;
use xpx::config::{Config, ReferencesConfig};
use xpx::diagnostic::apply_fixes;
use xpx::python_ast::Stmt;
use xpx::python_ast::statement_visitor::{StatementVisitor, walk_stmt};
use xpx::python_parser::parse_module;
use xpx::registry::{
    FixSafety, PACK_FIX_SAFETY_OVERRIDES, PACK_UNEXERCISED_FIX_REASONS, Pack, PackSet, RuleMeta,
    RuleSet, Severity, all_rules,
};

/// Explicit allowlist for curated rules that genuinely have no `# xpd:` marker anywhere in
/// `curated-rules/samples`. Pre-populated in Wave 0 by scanning all 566 rules.
const RULES_WITHOUT_POSITIVE_MARKERS: &[&str] = &[
    "python/canonical-api",
    "python/mock-return-echo",
    "untangle/dotted-symbol-alias",
    "python/module-getattr-shim",
    // Workflow fixtures have no markers. Their fixes are exercised explicitly below.
    "feature-engineering/rolling-crosses-groups",
    "feature-engineering/rolling-includes-current",
    "feature-engineering/target-encoder-before-outer-cv",
    "time-series/gap-unsafe-lag",
    "time-series/mape-on-intermittent",
    "time-series/missing-future-exog",
    "time-series/random-time-split",
    "time-series/ungrouped-lag",
];

/// Packs exercised together in the shared `samples/nixtla/` fixture directory.
const NIXTLA_PACKS: &[Pack] = &[
    Pack::Coreforecast,
    Pack::Hierarchicalforecast,
    Pack::Mlforecast,
    Pack::Statsforecast,
    Pack::Utilsforecast,
];

#[derive(Debug, Deserialize)]
struct SpecCatalog {
    rules: Vec<SpecRule>,
}

#[derive(Debug, Deserialize)]
struct SpecRule {
    id: String,
    full_id: String,
    severity: String,
    tier: Option<String>,
    #[serde(default)]
    variants: Vec<SpecVariant>,
}

#[derive(Debug, Deserialize)]
struct SpecVariant {
    fix_safety: Option<String>,
}

struct SpecIndex {
    by_full_id: BTreeMap<String, SpecRule>,
    by_short_name: BTreeMap<String, Vec<String>>,
}

fn curated_rules_root() -> PathBuf {
    std::env::var_os("XPX_CURATED_RULES_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(
            || Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/curated"),
            PathBuf::from,
        )
}

fn insert_catalog_rules(
    catalog_path: &Path,
    by_full_id: &mut BTreeMap<String, SpecRule>,
    by_short_name: &mut BTreeMap<String, Vec<String>>,
) {
    let raw = fs::read_to_string(catalog_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", catalog_path.display()));
    let catalog: SpecCatalog = serde_json::from_str(&raw)
        .unwrap_or_else(|e| panic!("failed to parse {}: {e}", catalog_path.display()));
    for rule in catalog.rules {
        if by_full_id.contains_key(&rule.full_id) {
            continue;
        }
        by_short_name
            .entry(rule.id.clone())
            .or_default()
            .push(rule.full_id.clone());
        by_full_id.insert(rule.full_id.clone(), rule);
    }
}

fn load_spec_index(root: &Path) -> Option<SpecIndex> {
    let pure_path = root.join("rules-pure.json");
    if !pure_path.is_file() {
        assert!(
            std::env::var_os("XPX_REQUIRE_GOLDEN").is_none(),
            "curated-rules catalog not found at {}",
            pure_path.display()
        );
        return None;
    }
    let mut by_full_id = BTreeMap::new();
    let mut by_short_name: BTreeMap<String, Vec<String>> = BTreeMap::new();
    insert_catalog_rules(&pure_path, &mut by_full_id, &mut by_short_name);

    let fact_gated_path = root.join("rules-fact-gated.json");
    let behavioral_path = root.join("rules-behavioral.json");
    let all_path = root.join("rules-all.json");
    if fact_gated_path.is_file() {
        insert_catalog_rules(&fact_gated_path, &mut by_full_id, &mut by_short_name);
    } else if all_path.is_file() {
        insert_catalog_rules(&all_path, &mut by_full_id, &mut by_short_name);
    } else {
        assert!(
            std::env::var_os("XPX_REQUIRE_GOLDEN").is_none(),
            "fact-gated catalog not found at {} or {}",
            fact_gated_path.display(),
            all_path.display()
        );
    }
    if behavioral_path.is_file() {
        insert_catalog_rules(&behavioral_path, &mut by_full_id, &mut by_short_name);
    } else if all_path.is_file() {
        insert_catalog_rules(&all_path, &mut by_full_id, &mut by_short_name);
    } else {
        assert!(
            std::env::var_os("XPX_REQUIRE_GOLDEN").is_none(),
            "behavioral catalog not found at {} or {}",
            behavioral_path.display(),
            all_path.display()
        );
    }

    Some(SpecIndex {
        by_full_id,
        by_short_name,
    })
}

fn check_sample(
    source: &str,
    path: &Path,
    rules: &RuleSet,
    config: &Config,
) -> xpx::FileCheckResult {
    #[cfg(feature = "typed")]
    let result = {
        // Nested fixture directories model projects with sibling imports and package
        // initializers. Top-level samples in each pack are independent snippets.
        let fixture = (path.components().count() > 3).then(|| curated_rules_root().join(path));
        xpx::types::check_fixture_hermetic(source, path, rules, config, fixture.as_deref())
    };
    #[cfg(not(feature = "typed"))]
    let result = xpx::check_source_with_config(source, path, rules, config);
    assert!(
        result.io_error.is_none(),
        "{}: {:?}",
        path.display(),
        result.io_error
    );
    for diag in &result.diagnostics {
        if diag.rule.requires_types() {
            assert!(
                !diag.evidence.is_empty(),
                "{}:{}: typed rule {} has no evidence",
                path.display(),
                diag.location.line,
                diag.rule.id
            );
            for evidence in &diag.evidence {
                if evidence.origin.is_none() {
                    assert_ne!(&source[evidence.range], "");
                } else {
                    assert!(!evidence.range.is_empty());
                }
            }
        }
    }
    result
}

// No external specification or sample markers. These contracts have their own CLI fixtures.
const NATIVE_RULES: &[&str] = &["scipy/unchecked-solver-convergence"];

fn curated_rules() -> impl Iterator<Item = &'static RuleMeta> {
    all_rules()
        .iter()
        .copied()
        .filter(|rule| !NATIVE_RULES.contains(&rule.id))
}

fn exercised_rules() -> impl Iterator<Item = &'static RuleMeta> {
    curated_rules().filter(|rule| cfg!(feature = "typed") || !rule.requires_types())
}

fn virtual_sample_path(samples_root: &Path, path: &Path) -> PathBuf {
    // Strip the checkout prefix (e.g. `tests/fixtures/curated/samples`) so ancestor `tests`
    // components never trigger `is_test_path` rules on non-test golden samples.
    Path::new("samples").join(path.strip_prefix(samples_root).unwrap_or(path))
}

fn collect_all_sample_files(samples_root: &Path) -> Vec<PathBuf> {
    xpx::collect_python_files(&[samples_root.to_path_buf()])
        .expect("failed to collect golden sample files")
}

fn packs_for_sample(samples_root: &Path, path: &Path) -> PackSet {
    let mut set = PackSet::default();
    let Some(rel) = path.strip_prefix(samples_root).ok() else {
        return set;
    };
    let Some(first) = rel.components().next().and_then(|c| c.as_os_str().to_str()) else {
        return set;
    };
    if first == "nixtla" {
        for &pack in NIXTLA_PACKS {
            set.insert(pack);
        }
        return set;
    }
    if let Some(pack) = Pack::ALL.iter().copied().find(|p| p.as_str() == first) {
        set.insert(pack);
    }
    set
}

fn file_imported_roots(source: &str) -> BTreeSet<String> {
    struct ImportRoots {
        roots: BTreeSet<String>,
    }
    impl<'a> StatementVisitor<'a> for ImportRoots {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            match stmt {
                Stmt::Import(import_stmt) => {
                    for alias in &import_stmt.names {
                        if let Some(root) = alias.name.as_str().split('.').next() {
                            self.roots.insert(root.to_string());
                        }
                    }
                }
                Stmt::ImportFrom(import_from) => {
                    if import_from.level == 0
                        && let Some(module) = &import_from.module
                        && let Some(root) = module.as_str().split('.').next()
                    {
                        self.roots.insert(root.to_string());
                    }
                }
                _ => walk_stmt(self, stmt),
            }
        }
    }
    let Ok(parsed) = parse_module(source) else {
        return BTreeSet::new();
    };
    let mut collector = ImportRoots {
        roots: BTreeSet::new(),
    };
    collector.visit_body(&parsed.syntax().body);
    collector.roots
}

fn resolve_marker_token<'a>(
    token: &str,
    sample_packs: PackSet,
    imports: &BTreeSet<String>,
    spec: &'a SpecIndex,
) -> Option<&'a str> {
    if let Some(rule) = spec.by_full_id.get(token) {
        return Some(rule.full_id.as_str());
    }
    let mut own_matches: Vec<&'a str> = Pack::ALL
        .iter()
        .copied()
        .filter(|&pack| sample_packs.contains(pack))
        .filter_map(|pack| {
            let candidate = format!("{}/{token}", pack.as_str());
            spec.by_full_id.get(&candidate).map(|r| r.full_id.as_str())
        })
        .collect();
    if own_matches.len() == 1 {
        return own_matches.pop();
    }
    let candidates = spec.by_short_name.get(token)?;
    if candidates.len() == 1 {
        return Some(candidates[0].as_str());
    }
    // Disambiguate shared short names (e.g. `early-stop-on-test`) by file imports.
    let mut matching: Vec<&str> = candidates
        .iter()
        .filter_map(|full_id| {
            let (pack_name, _) = full_id.split_once('/')?;
            imports.contains(pack_name).then_some(full_id.as_str())
        })
        .collect();
    if matching.len() == 1 {
        return matching.pop();
    }
    None
}

struct ExpectedMarkers {
    own: BTreeMap<(usize, String), usize>,
    foreign: BTreeMap<(usize, String), usize>,
}

/// Extract `(line_number, full_rule_id)` multiset counts from `# xpd: <id>[, <id>...]` comments,
/// split into own-pack markers (exact 0-FP/0-FN) and foreign-pack markers (positive-hit check).
fn parse_expected_markers(
    source: &str,
    sample_packs: PackSet,
    spec: &SpecIndex,
    registered_by_id: &BTreeMap<&str, &'static RuleMeta>,
) -> ExpectedMarkers {
    let mut own = BTreeMap::new();
    let mut foreign = BTreeMap::new();
    let imports = file_imported_roots(source);

    for (idx, line) in source.lines().enumerate() {
        let Some((_, rest)) = line.split_once("# xpd:") else {
            continue;
        };
        let payload = rest.split('#').next().unwrap_or(rest);
        let line_no = idx + 1;
        for raw_id in payload.split(',') {
            let token = raw_id.trim();
            if token.is_empty() {
                continue;
            }
            let Some(full_id) = resolve_marker_token(token, sample_packs, &imports, spec) else {
                continue;
            };
            let Some(&rule) = registered_by_id.get(full_id) else {
                continue;
            };
            let target = if sample_packs.contains(rule.pack) {
                &mut own
            } else {
                &mut foreign
            };
            *target.entry((line_no, rule.id.to_string())).or_insert(0) += 1;
        }
    }

    ExpectedMarkers { own, foreign }
}

fn unexercised_fix_allowlist() -> BTreeMap<&'static str, &'static str> {
    let mut map = BTreeMap::new();
    for entries in PACK_UNEXERCISED_FIX_REASONS {
        for &(id, reason) in *entries {
            assert!(
                !reason.trim().is_empty(),
                "UNEXERCISED_FIX_REASONS entry for `{id}` must state a reason"
            );
            assert!(
                map.insert(id, reason).is_none(),
                "duplicate UNEXERCISED_FIX_REASONS entry for `{id}`"
            );
        }
    }
    map
}

fn fix_safety_overrides() -> BTreeMap<&'static str, (FixSafety, &'static str)> {
    let mut map = BTreeMap::new();
    for entries in PACK_FIX_SAFETY_OVERRIDES {
        for &(id, safety, reason) in *entries {
            assert!(
                !reason.trim().is_empty(),
                "FIX_SAFETY_OVERRIDES entry for `{id}` must state a reason"
            );
            assert!(
                map.insert(id, (safety, reason)).is_none(),
                "duplicate FIX_SAFETY_OVERRIDES entry for `{id}`"
            );
        }
    }
    map
}

fn derive_spec_fix_safety(spec: &SpecRule) -> FixSafety {
    let mut has_safe = false;
    let mut has_unsafe = false;
    for variant in &spec.variants {
        match variant.fix_safety.as_deref() {
            Some("safe") => has_safe = true,
            Some("unsafe") => has_unsafe = true,
            Some(other) => panic!(
                "unexpected fix_safety `{other}` in catalog for `{}`",
                spec.full_id
            ),
            None => {}
        }
    }
    match (has_safe, has_unsafe) {
        (true, true) => FixSafety::Mixed,
        (true, false) => FixSafety::Safe,
        (false, true) => FixSafety::Unsafe,
        (false, false) => FixSafety::None,
    }
}

fn parse_spec_severity(spec: &SpecRule) -> Severity {
    match spec.severity.as_str() {
        "error" => Severity::Error,
        "warning" => Severity::Warning,
        "info" => Severity::Info,
        "hint" => Severity::Hint,
        other => panic!(
            "unexpected severity `{other}` in catalog for `{}`",
            spec.full_id
        ),
    }
}

fn apply_fixes_to_fixpoint_from_initial(
    initial: &str,
    initial_result: &xpx::FileCheckResult,
    path: &Path,
    rule_set: &RuleSet,
    config: &Config,
    include_unsafe: bool,
) -> (String, usize, Option<xpx::FileCheckResult>) {
    assert!(
        initial_result.syntax_error.is_none(),
        "autofix input has invalid Python in {}: {:?}",
        path.display(),
        initial_result.syntax_error
    );
    let (updated, applied) = apply_fixes(initial, &initial_result.diagnostics, include_unsafe);
    if applied == 0 || updated == initial {
        return (initial.to_string(), 0, None);
    }
    let mut current = updated;
    let mut total = applied;
    for _ in 1..10 {
        let res = check_sample(&current, path, rule_set, config);
        assert!(
            res.syntax_error.is_none(),
            "autofix produced invalid Python in {}: {:?}",
            path.display(),
            res.syntax_error
        );
        let (next, next_applied) = apply_fixes(&current, &res.diagnostics, include_unsafe);
        if next_applied == 0 || next == current {
            return (current, total, Some(res));
        }
        current = next;
        total += next_applied;
    }
    let final_res = check_sample(&current, path, rule_set, config);
    assert!(
        final_res.syntax_error.is_none(),
        "autofix produced invalid Python in {}: {:?}",
        path.display(),
        final_res.syntax_error
    );
    (current, total, Some(final_res))
}

fn golden_sample_config(samples_root: &Path) -> Config {
    let source_names = samples_root.join("python/source_names.py");
    let source_names = std::fs::canonicalize(&source_names).unwrap_or(source_names);
    Config::with_references(
        Path::new("samples"),
        ReferencesConfig {
            citation_paths: vec![PathBuf::from(".")],
            name_paths: vec![PathBuf::from(".")],
            banned_words: vec!["webel".to_string()],
            title_acronym_paths: vec![source_names.clone()],
            surname_reference_paths: vec![source_names],
            ..ReferencesConfig::default()
        },
    )
}

#[test]
fn pure_fact_gated_evidence_points_into_the_sample_in_both_formats() {
    use xpx::diagnostic::{OutputFormat, format_diagnostics};

    let root = curated_rules_root();
    let mut path = root.join("rules-fact-gated.json");
    if !path.is_file() {
        path = root.join("rules-all.json");
    }
    if !path.is_file() || !root.join("samples").is_dir() {
        assert!(
            std::env::var_os("XPX_REQUIRE_GOLDEN").is_none(),
            "missing fixtures in {}",
            root.display()
        );
        return;
    }
    let catalog: SpecCatalog = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    let ids: Vec<_> = catalog
        .rules
        .into_iter()
        .filter(|spec| spec.tier.as_deref().is_none_or(|tier| tier == "fact_gated"))
        .filter(|spec| {
            all_rules()
                .iter()
                .any(|r| r.id == spec.full_id && !r.requires_types())
        })
        .map(|spec| spec.full_id)
        .collect();
    assert!(!ids.is_empty(), "no pure fact-gated rules in the catalog");
    let rules = RuleSet::from_selectors(&ids, &[]).unwrap();
    let root = &root.join("samples");
    let mut seen = BTreeSet::new();
    for path in collect_all_sample_files(root) {
        let source = fs::read_to_string(&path).unwrap();
        let path = virtual_sample_path(root, &path);
        let result = xpx::check_source(&source, &path, &rules);
        if result.diagnostics.is_empty() {
            continue;
        }
        let mut summary = xpx::CheckSummary {
            diagnostics: result.diagnostics,
            ..Default::default()
        };
        summary.sources.insert(path.clone(), source);
        let pretty = format_diagnostics(&summary, OutputFormat::Pretty, false);
        let json: Vec<serde_json::Value> =
            serde_json::from_str(&format_diagnostics(&summary, OutputFormat::Json, false)).unwrap();
        assert_eq!(json.len(), summary.diagnostics.len());
        for (diag, rendered) in summary.diagnostics.iter().zip(json) {
            let item = &rendered["evidence"][0];
            assert_eq!(item["kind"], "note", "{diag:?}");
            let note = item["note"].as_str().unwrap();
            assert_ne!(note.trim(), "");
            let start = usize::try_from(item["start"].as_u64().unwrap()).unwrap();
            let end = usize::try_from(item["end"].as_u64().unwrap()).unwrap();
            assert_ne!(summary.sources[&path][start..end].trim(), "");
            let pos = &item["location"];
            assert!(
                pretty.contains(&format!("{}:{}: {note}", pos["line"], pos["column"])),
                "{pretty}"
            );
            seen.insert(diag.rule.id);
        }
    }
    assert_eq!(seen, ids.iter().map(String::as_str).collect());
}

struct GoldenSampleOutcome {
    hits: Vec<&'static str>,
    emitted_fixes: Vec<&'static str>,
    failures: Vec<String>,
}

fn verify_golden_sample(
    samples_root: &Path,
    path: &Path,
    spec: &SpecIndex,
    registered_by_id: &BTreeMap<&str, &'static RuleMeta>,
    rule_set: &RuleSet,
    sample_config: &Config,
) -> GoldenSampleOutcome {
    let sample_packs = packs_for_sample(samples_root, path);
    let virtual_path = virtual_sample_path(samples_root, path);
    let source = fs::read_to_string(path).expect("failed to read golden sample");
    let expected = parse_expected_markers(&source, sample_packs, spec, registered_by_id);

    let result = check_sample(&source, &virtual_path, rule_set, sample_config);
    assert!(
        result.syntax_error.is_none(),
        "unexpected syntax error in {}: {:?}",
        path.display(),
        result.syntax_error
    );

    let mut actual_own: BTreeMap<(usize, String), usize> = BTreeMap::new();
    let mut actual_foreign: BTreeMap<(usize, String), usize> = BTreeMap::new();
    let mut hits = Vec::new();
    let mut emitted_fixes = Vec::new();
    let mut failures = Vec::new();

    for diag in &result.diagnostics {
        if let Some(fix) = &diag.fix {
            emitted_fixes.push(diag.rule.id);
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
        let key = (diag.location.line.get(), diag.rule.id.to_string());
        if sample_packs.contains(diag.rule.pack) {
            hits.push(diag.rule.id);
            *actual_own.entry(key).or_insert(0) += 1;
        } else {
            *actual_foreign.entry(key).or_insert(0) += 1;
        }
    }

    let rel = path.strip_prefix(samples_root).unwrap_or(path);
    let mut lines = Vec::new();
    if expected.own != actual_own {
        for (key, exp_count) in &expected.own {
            let act_count = actual_own.get(key).copied().unwrap_or(0);
            if act_count < *exp_count {
                lines.push(format!(
                    "  missing line {} `{}` (expected {}, got {})",
                    key.0, key.1, exp_count, act_count
                ));
            }
        }
        for (key, act_count) in &actual_own {
            let exp_count = expected.own.get(key).copied().unwrap_or(0);
            if *act_count > exp_count {
                lines.push(format!(
                    "  unexpected line {} `{}` (expected {}, got {})",
                    key.0, key.1, exp_count, act_count
                ));
            }
        }
    }
    for (key, exp_count) in &expected.foreign {
        let act_count = actual_foreign.get(key).copied().unwrap_or(0);
        if act_count < *exp_count {
            lines.push(format!(
                "  missing foreign marker line {} `{}` (expected {}, got {})",
                key.0, key.1, exp_count, act_count
            ));
        }
        if let Some(&rule) = registered_by_id.get(key.1.as_str()) {
            for _ in 0..act_count.min(*exp_count) {
                hits.push(rule.id);
            }
        }
    }
    if !lines.is_empty() {
        failures.push(format!("{}:\n{}", rel.display(), lines.join("\n")));
    }

    GoldenSampleOutcome {
        hits,
        emitted_fixes,
        failures,
    }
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
    let Some(spec) = load_spec_index(&root) else {
        return;
    };

    let registered_by_id: BTreeMap<&str, &'static RuleMeta> =
        exercised_rules().map(|r| (r.id, r)).collect();
    let unexercised_allowlist = unexercised_fix_allowlist();
    let rule_set = RuleSet::default().without_selectors(NATIVE_RULES);
    let sample_config = golden_sample_config(&samples_root);
    let mut hits_per_rule: BTreeMap<&str, usize> = exercised_rules().map(|r| (r.id, 0)).collect();
    let mut rules_with_emitted_fix: BTreeSet<&str> = BTreeSet::new();
    let mut failures = Vec::new();

    let files = collect_all_sample_files(&samples_root);
    let outcomes: Vec<GoldenSampleOutcome> = files
        .par_iter()
        .map(|path| {
            verify_golden_sample(
                &samples_root,
                path,
                &spec,
                &registered_by_id,
                &rule_set,
                &sample_config,
            )
        })
        .collect();

    for outcome in outcomes {
        for rule_id in outcome.hits {
            *hits_per_rule.entry(rule_id).or_insert(0) += 1;
        }
        rules_with_emitted_fix.extend(outcome.emitted_fixes);
        failures.extend(outcome.failures);
    }

    for (rule_id, count) in hits_per_rule {
        if count == 0 && !RULES_WITHOUT_POSITIVE_MARKERS.contains(&rule_id) {
            failures.push(format!(
                "rule `{rule_id}` had 0 positive golden hits (add sample coverage or allowlist)"
            ));
        }
    }

    for rule in exercised_rules().filter(|r| r.fix_safety != FixSafety::None) {
        if RULES_WITHOUT_POSITIVE_MARKERS.contains(&rule.id)
            || unexercised_allowlist.contains_key(rule.id)
        {
            continue;
        }
        if !rules_with_emitted_fix.contains(rule.id) {
            failures.push(format!(
                "fixable rule `{}` ({:?}) never emitted a fix across golden samples (add fix or record reason in UNEXERCISED_FIX_REASONS)",
                rule.id, rule.fix_safety
            ));
        }
    }

    assert!(
        failures.is_empty(),
        "Golden test mismatches:\n\n{}",
        failures.join("\n\n")
    );
}

fn verify_sample_autofixes(
    samples_root: &Path,
    path: &Path,
    rule_set: &RuleSet,
    sample_config: &Config,
) -> Vec<&'static str> {
    let virtual_path = virtual_sample_path(samples_root, path);
    let source = fs::read_to_string(path).expect("failed to read sample");
    let initial = check_sample(&source, &virtual_path, rule_set, sample_config);
    let mut safe_rules = Vec::new();
    for diag in &initial.diagnostics {
        if diag
            .fix
            .as_ref()
            .is_some_and(|f| f.applicability().is_safe())
        {
            safe_rules.push(diag.rule.id);
        }
    }

    let (_, safe_applied, safe_after) = apply_fixes_to_fixpoint_from_initial(
        &source,
        &initial,
        &virtual_path,
        rule_set,
        sample_config,
        false,
    );
    if safe_applied > 0 {
        let after = safe_after.expect("applied safe fixes must produce a checked final result");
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

    let _ = apply_fixes_to_fixpoint_from_initial(
        &source,
        &initial,
        &virtual_path,
        rule_set,
        sample_config,
        true,
    );
    safe_rules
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

    let unexercised_allowlist = unexercised_fix_allowlist();
    let rule_set = RuleSet::default().without_selectors(NATIVE_RULES);
    let sample_config = golden_sample_config(&samples_root);

    let files = collect_all_sample_files(&samples_root);
    let safe_rules_exercised: BTreeSet<&str> = files
        .par_iter()
        .flat_map_iter(|path| {
            verify_sample_autofixes(&samples_root, path, &rule_set, &sample_config)
        })
        .collect();

    for rule in exercised_rules().filter(|r| r.fix_safety == FixSafety::Safe) {
        if RULES_WITHOUT_POSITIVE_MARKERS.contains(&rule.id)
            || unexercised_allowlist.contains_key(rule.id)
        {
            continue;
        }
        assert!(
            safe_rules_exercised.contains(rule.id),
            "safe rule `{}` was never exercised by golden autofix verification",
            rule.id
        );
    }
}

#[test]
fn registered_rules_match_pure_spec_metadata_and_exercise_fixes() {
    let root = curated_rules_root();
    let Some(spec) = load_spec_index(&root) else {
        return;
    };

    let overrides = fix_safety_overrides();
    let unexercised_allowlist = unexercised_fix_allowlist();
    let registered_ids: BTreeSet<&str> = all_rules().iter().map(|r| r.id).collect();
    let mut failures = Vec::new();

    for &id in overrides.keys() {
        if !registered_ids.contains(id) {
            failures.push(format!(
                "FIX_SAFETY_OVERRIDES references unregistered rule `{id}`"
            ));
        }
    }
    for &id in unexercised_allowlist.keys() {
        if !registered_ids.contains(id) {
            failures.push(format!(
                "UNEXERCISED_FIX_REASONS references unregistered rule `{id}`"
            ));
        }
    }

    for rule in curated_rules() {
        let Some(spec_rule) = spec.by_full_id.get(rule.id) else {
            failures.push(format!(
                "registered rule `{}` not found in rules-pure.json, rules-fact-gated.json, or rules-behavioral.json",
                rule.id
            ));
            continue;
        };
        let expected_severity = parse_spec_severity(spec_rule);
        if rule.severity != expected_severity {
            failures.push(format!(
                "rule `{}` severity mismatch: registered {:?}, spec {:?}",
                rule.id, rule.severity, expected_severity
            ));
        }
        let expected_fix_safety = overrides
            .get(rule.id)
            .map_or_else(|| derive_spec_fix_safety(spec_rule), |&(safety, _)| safety);
        if rule.fix_safety != expected_fix_safety {
            failures.push(format!(
                "rule `{}` fix_safety mismatch: registered {:?}, expected {:?}",
                rule.id, rule.fix_safety, expected_fix_safety
            ));
        }
    }

    assert!(
        failures.is_empty(),
        "Spec parity failures:\n\n{}",
        failures.join("\n")
    );
}

#[test]
fn citation_outside_references_stays_silent_without_citation_paths_on_golden_sample() {
    let root = curated_rules_root();
    let sample = root.join("samples/python/source_names.py");
    if !sample.is_file() {
        assert!(
            std::env::var_os("XPX_REQUIRE_GOLDEN").is_none(),
            "golden sample not found at {}",
            sample.display()
        );
        return;
    }
    let source = fs::read_to_string(&sample).expect("read source_names.py");
    let rule_set =
        RuleSet::from_selectors(&["python/citation-outside-references".to_string()], &[])
            .expect("valid selector");
    let unconfigured = xpx::check_source(
        &source,
        Path::new("samples/python/source_names.py"),
        &rule_set,
    );
    assert!(
        unconfigured.diagnostics.is_empty(),
        "citation-outside-references must stay silent when citation-paths is unconfigured, got: {:?}",
        unconfigured.diagnostics
    );
}

#[test]
fn source_derived_name_stays_silent_when_unconfigured_on_golden_sample() {
    let root = curated_rules_root();
    let sample = root.join("samples/python/source_names.py");
    if !sample.is_file() {
        assert!(
            std::env::var_os("XPX_REQUIRE_GOLDEN").is_none(),
            "golden sample not found at {}",
            sample.display()
        );
        return;
    }
    let source = fs::read_to_string(&sample).expect("read source_names.py");
    let rule_set = RuleSet::from_selectors(&["python/source-derived-name".to_string()], &[])
        .expect("valid selector");
    let unconfigured = xpx::check_source(&source, &sample, &rule_set);
    assert!(
        unconfigured.diagnostics.is_empty(),
        "source-derived-name must stay silent when no source words are configured, got: {:?}",
        unconfigured.diagnostics
    );
}

#[test]
fn workflow_fixes_require_unsafe_and_clear_their_markerless_samples() {
    let root = curated_rules_root().join("samples");
    let config = Config::parse_xpx_toml(
        r#"
        [[workflow.features]]
        node = "historical_price"
        owner = "features.py"
        rolling = { source = "price", prior_only = true, group_keys = ["zone"] }
        "#,
        &root.join("feature-engineering"),
        None,
    )
    .expect("workflow metadata");
    for (id, sample) in [
        (
            "feature-engineering/rolling-includes-current",
            "features.py",
        ),
        (
            "feature-engineering/target-encoder-before-outer-cv",
            "train.py",
        ),
        ("time-series/random-time-split", "faults.py"),
    ] {
        let path = root
            .join(id.split_once('/').expect("pack/rule").0)
            .join(sample);
        if !path.is_file() && std::env::var_os("XPX_REQUIRE_GOLDEN").is_none() {
            continue;
        }
        let source = fs::read_to_string(&path).expect("workflow fixture");
        let rules = RuleSet::from_selectors(&[id.to_owned()], &[]).expect("workflow rule");
        let check = |text| check_sample(text, &path, &rules, &config);
        let before = check(&source);
        assert_eq!(before.diagnostics.len(), 1, "{id}");
        let diagnostic = &before.diagnostics[0];
        assert_eq!(diagnostic.rule.id, id);
        assert_eq!(diagnostic.rule.fix_safety, FixSafety::Unsafe);
        assert_eq!(
            diagnostic
                .fix
                .as_ref()
                .expect("workflow fix")
                .applicability(),
            Applicability::Unsafe
        );
        assert_eq!(apply_fixes(&source, &before.diagnostics, false).1, 0);
        let (fixed, count) = apply_fixes(&source, &before.diagnostics, true);
        assert_eq!(count, 1, "{id}");
        let after = check(&fixed);
        assert!(
            after.syntax_error.is_none() && after.diagnostics.is_empty(),
            "{id} got {fixed}"
        );
    }
}
