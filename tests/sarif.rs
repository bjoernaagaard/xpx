use std::collections::HashSet;
use std::fs;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use serde_json::Value;

fn run_stdin(bin: &str, args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn xpx");
    if let Err(err) = child.stdin.as_mut().expect("piped stdin").write_all(input) {
        assert_eq!(
            err.kind(),
            std::io::ErrorKind::BrokenPipe,
            "write stdin: {err}"
        );
    }
    child.wait_with_output().expect("wait xpx")
}

fn is_valid_rfc3986_uri(uri: &str) -> bool {
    if uri.is_empty() {
        return false;
    }
    let bytes = uri.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%' {
            if i + 2 >= bytes.len()
                || !bytes[i + 1].is_ascii_hexdigit()
                || !bytes[i + 2].is_ascii_hexdigit()
            {
                return false;
            }
            i += 3;
            continue;
        }
        let ok = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/' | b':');
        if !ok {
            return false;
        }
        i += 1;
    }
    // Relative URI references must not have a colon in their first path segment.
    if !uri.starts_with("file://")
        && let Some(first_seg) = uri.split('/').next()
        && first_seg.contains(':')
    {
        return false;
    }
    true
}

fn assert_valid_sarif_region(region: &Value) {
    let obj = region.as_object().expect("region must be an object");
    let start_line = obj
        .get("startLine")
        .and_then(Value::as_u64)
        .expect("region.startLine must be integer");
    assert!(start_line >= 1, "startLine >= 1: {region}");
    if let Some(start_col) = obj.get("startColumn") {
        let col = start_col.as_u64().expect("startColumn must be integer");
        assert!(col >= 1, "startColumn >= 1: {region}");
    }
    if let Some(end_line_val) = obj.get("endLine") {
        let end_line = end_line_val.as_u64().expect("endLine must be integer");
        assert!(end_line >= start_line, "endLine >= startLine: {region}");
        if let Some(end_col_val) = obj.get("endColumn") {
            let end_col = end_col_val.as_u64().expect("endColumn must be integer");
            assert!(end_col >= 1, "endColumn >= 1: {region}");
            if end_line == start_line
                && let Some(start_col) = obj.get("startColumn").and_then(Value::as_u64)
            {
                assert!(end_col >= start_col, "endColumn >= startColumn: {region}");
            }
        }
    }
}

fn assert_valid_sarif_rules(driver: &Value) -> Vec<&str> {
    let rules = driver["rules"]
        .as_array()
        .expect("driver.rules must be an array");
    let mut rule_ids = Vec::with_capacity(rules.len());
    let mut seen_rule_ids = HashSet::new();
    for rule in rules {
        let id = rule["id"].as_str().expect("rule.id string");
        assert!(seen_rule_ids.insert(id), "duplicate rule descriptor: {id}");
        rule_ids.push(id);
        assert!(rule["name"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(
            rule["shortDescription"]["text"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        );
        assert!(
            rule["fullDescription"]["text"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        );
        assert!(rule["help"]["text"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(matches!(
            rule["defaultConfiguration"]["level"].as_str(),
            Some("error" | "warning" | "note")
        ));
        assert!(rule["properties"]["pack"].is_string());
        assert!(rule["properties"]["fixSafety"].is_string());
        assert!(rule["properties"]["tags"].is_array());
    }
    let mut sorted_rule_ids = rule_ids.clone();
    sorted_rule_ids.sort_unstable();
    assert_eq!(
        rule_ids, sorted_rule_ids,
        "driver.rules must be sorted by id"
    );
    rule_ids
}

fn assert_valid_sarif_notifications(driver: &Value, run: &Value) {
    let notif_descriptors = driver
        .get("notifications")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let mut notif_ids = Vec::with_capacity(notif_descriptors.len());
    for desc in notif_descriptors {
        let id = desc["id"].as_str().expect("notification descriptor id");
        notif_ids.push(id);
        assert!(
            desc["shortDescription"]["text"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        );
        assert!(matches!(
            desc["defaultConfiguration"]["level"].as_str(),
            Some("error" | "warning" | "note")
        ));
    }
    let mut sorted_notif_ids = notif_ids.clone();
    sorted_notif_ids.sort_unstable();
    assert_eq!(notif_ids, sorted_notif_ids);

    let invocations = run["invocations"]
        .as_array()
        .expect("invocations must be an array");
    assert_eq!(invocations.len(), 1);
    assert!(invocations[0]["executionSuccessful"].is_boolean());
    let Some(notifs) = invocations[0]
        .get("toolExecutionNotifications")
        .and_then(Value::as_array)
    else {
        return;
    };
    for notif in notifs {
        let desc_id = notif["descriptor"]["id"]
            .as_str()
            .expect("notification descriptor.id");
        let desc_idx = usize::try_from(
            notif["descriptor"]["index"]
                .as_u64()
                .expect("notification descriptor.index"),
        )
        .expect("index fits usize");
        assert_eq!(notif_ids.get(desc_idx).copied(), Some(desc_id));
        assert!(matches!(
            notif["level"].as_str(),
            Some("error" | "warning" | "note")
        ));
        assert!(
            notif["message"]["text"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        );
        for loc in notif["locations"]
            .as_array()
            .expect("notification locations")
        {
            let phys = &loc["physicalLocation"];
            let uri = phys["artifactLocation"]["uri"]
                .as_str()
                .expect("notification uri");
            assert!(is_valid_rfc3986_uri(uri), "invalid RFC 3986 URI: {uri}");
            if let Some(region) = phys.get("region") {
                assert_valid_sarif_region(region);
            }
        }
    }
}

fn assert_valid_sarif_results(run: &Value, rule_ids: &[&str]) {
    let results = run["results"].as_array().expect("results must be an array");
    for res in results {
        let rule_id = res["ruleId"].as_str().expect("result.ruleId");
        let rule_idx = usize::try_from(res["ruleIndex"].as_u64().expect("result.ruleIndex"))
            .expect("ruleIndex fits usize");
        assert_eq!(rule_ids.get(rule_idx).copied(), Some(rule_id));
        assert!(matches!(
            res["level"].as_str(),
            Some("error" | "warning" | "note")
        ));
        assert!(
            res["message"]["text"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        );

        let locs = res["locations"].as_array().expect("result.locations");
        assert_eq!(locs.len(), 1);
        let phys = &locs[0]["physicalLocation"];
        let uri = phys["artifactLocation"]["uri"]
            .as_str()
            .expect("artifactLocation.uri");
        assert!(is_valid_rfc3986_uri(uri), "invalid RFC 3986 URI: {uri}");
        assert_valid_sarif_region(&phys["region"]);

        let fp = res["partialFingerprints"]["primaryLocationLineHash"]
            .as_str()
            .expect("primaryLocationLineHash");
        let (hex_part, occ_part) = fp.split_once(':').expect("hash:occ format");
        assert_eq!(hex_part.len(), 16, "expected 64-bit hex hash: {fp}");
        assert!(
            hex_part
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
            "expected lowercase hex: {fp}"
        );
        let occ: usize = occ_part.parse().expect("positive occurrence counter");
        assert!(occ >= 1, "occurrence counter >= 1: {fp}");
    }
}

/// Validates structural invariants of the OASIS SARIF 2.1.0 JSON schema on `doc`.
fn assert_valid_sarif_2_1_0(doc: &Value) {
    assert_eq!(
        doc["$schema"], "https://json.schemastore.org/sarif-2.1.0.json",
        "unexpected $schema"
    );
    assert_eq!(doc["version"], "2.1.0", "unexpected SARIF version");

    let runs = doc["runs"].as_array().expect("runs must be an array");
    assert_eq!(runs.len(), 1, "expected exactly 1 run");
    let run = &runs[0];
    assert_eq!(run["columnKind"], "unicodeCodePoints");
    assert_eq!(
        run["newlineSequences"],
        serde_json::json!(["\r\n", "\n", "\r"])
    );

    let driver = &run["tool"]["driver"];
    assert_eq!(driver["name"], "xpx");
    assert_eq!(driver["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        driver["informationUri"],
        "https://github.com/bjoernaagaard/xpx"
    );

    let rule_ids = assert_valid_sarif_rules(driver);
    assert_valid_sarif_notifications(driver, run);
    assert_valid_sarif_results(run, &rule_ids);
}

#[test]
fn evidence_preserves_sarif_and_single_line_formats() {
    use xpx::diagnostic::{Evidence, Fact, OutputFormat, format_diagnostics};
    use xpx::registry::RuleSet;

    let path = PathBuf::from("example.py");
    let source = "import pandas as pd\ndf['x'].apply(pd.Series)\n";
    let rules = RuleSet::from_selectors(&["pandas/apply-pd-series".into()], &[]).expect("rule");
    let mut summary = xpx::CheckSummary {
        diagnostics: xpx::check_source(source, &path, &rules).diagnostics,
        ..xpx::CheckSummary::default()
    };
    summary.sources.insert(path, source.into());
    let formats = [
        OutputFormat::Sarif,
        OutputFormat::Concise,
        OutputFormat::Github,
    ];
    let before = formats.map(|format| format_diagnostics(&summary, format, false));
    let diag = &mut summary.diagnostics[0];
    diag.evidence.push(Evidence {
        range: diag.range,
        fact: Fact::Note("first line\n::warning::second line".into()),
    });
    let after = formats.map(|format| format_diagnostics(&summary, format, false));
    assert_eq!(after, before);
    assert_valid_sarif_2_1_0(&serde_json::from_str(&after[0]).expect("SARIF"));
}

#[test]
fn sarif_empty_run_emits_valid_document_with_zero_chatter() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let out = run_stdin(
        bin,
        &["check", "--no-config", "--format", "sarif", "-"],
        b"x = 1\n",
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    let doc: Value = serde_json::from_slice(&out.stdout).expect("valid SARIF JSON");
    assert_valid_sarif_2_1_0(&doc);
    assert_eq!(
        doc["runs"][0]["tool"]["driver"]["rules"],
        serde_json::json!([])
    );
    assert_eq!(doc["runs"][0]["results"], serde_json::json!([]));
    assert_eq!(
        doc["runs"][0]["invocations"][0]["executionSuccessful"],
        true
    );
    assert!(
        doc["runs"][0]["invocations"][0]
            .get("toolExecutionNotifications")
            .is_none()
    );
}

#[test]
fn sarif_handles_unicode_multiline_spans_uri_encoding_and_severity_levels() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-sarif-unicode-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let sub = tmp.join("pkg dir");
    fs::create_dir_all(&sub).expect("create sub");

    // Non-ASCII + non-BMP emoji + multi-line call span + multiple severities (Windows-safe filename).
    let file_path = sub.join("café #1.py");
    let source = "\
import pandas as pd
import pymc as pm
import typing as typing

x = \"🚀café\" + str(pm.Normal(\"a\", mu=0, sd=1))
res = df[\"pair\"].apply(
    pd.Series
)
";
    fs::write(&file_path, source).expect("write unicode fixture");
    fs::write(
        tmp.join("xpx.toml"),
        r#"
format = "sarif"
select = [
    "python/import-alias",
    "pymc/removed-sd-parameter",
    "pandas/apply-pd-series",
]

[rules]
"python/import-alias" = "hint"
"#,
    )
    .expect("write xpx.toml");

    // Run from `tmp` with a relative path containing `./` to verify relative URI normalization
    // and config `format = "sarif"` discovery.
    let rel_out = Command::new(bin)
        .current_dir(&tmp)
        .args(["check", "./pkg dir/café #1.py"])
        .output()
        .expect("run sarif relative");
    assert_eq!(rel_out.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&rel_out.stderr), "");
    let rel_doc: Value = serde_json::from_slice(&rel_out.stdout).expect("valid sarif");
    assert_valid_sarif_2_1_0(&rel_doc);

    // Run from `tmp` with the absolute path to verify it normalizes to the exact same relative URI
    // and produces byte-identical SARIF output (including fingerprints!).
    let abs_out = Command::new(bin)
        .current_dir(&tmp)
        .args(["check"])
        .arg(&file_path)
        .output()
        .expect("run sarif absolute inside cwd");
    assert_eq!(abs_out.status.code(), Some(1));
    assert_eq!(rel_out.stdout, abs_out.stdout);

    let rules = rel_doc["runs"][0]["tool"]["driver"]["rules"]
        .as_array()
        .expect("rules array");
    let rule_ids: Vec<&str> = rules.iter().filter_map(|r| r["id"].as_str()).collect();
    assert_eq!(
        rule_ids,
        vec![
            "pandas/apply-pd-series",
            "pymc/removed-sd-parameter",
            "python/import-alias",
        ]
    );

    let results = rel_doc["runs"][0]["results"]
        .as_array()
        .expect("results array");
    assert_eq!(results.len(), 3, "{rel_doc}");

    let expected_uri = "pkg%20dir/caf%C3%A9%20%231.py";
    for res in results {
        assert_eq!(
            res["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
            expected_uri
        );
    }

    // Line 3: `import typing as typing` (overridden to Hint -> SARIF "note").
    assert_eq!(results[0]["ruleId"], "python/import-alias");
    assert_eq!(results[0]["level"], "note");
    assert_eq!(
        results[0]["locations"][0]["physicalLocation"]["region"]["startLine"],
        3
    );

    // Line 5: `x = "🚀café" + str(pm.Normal("a", mu=0, sd=1))`
    // Verify exact 1-based Unicode code-point columns for `sd=1` after emoji `🚀` and `é`.
    let line5 = source.lines().nth(4).expect("line 5");
    let sd_byte = line5.find("sd=1").expect("sd=1");
    let expected_start_col = line5[..sd_byte].chars().count() + 1;
    let expected_end_col = expected_start_col + "sd=1".chars().count();
    assert_eq!(results[1]["ruleId"], "pymc/removed-sd-parameter");
    assert_eq!(results[1]["level"], "error");
    let r1 = &results[1]["locations"][0]["physicalLocation"]["region"];
    assert_eq!(r1["startLine"], 5);
    assert_eq!(r1["startColumn"], expected_start_col);
    assert_eq!(r1["endLine"], 5);
    assert_eq!(r1["endColumn"], expected_end_col);

    // Lines 6..8: multi-line `df["pair"].apply(\n    pd.Series\n)`.
    assert_eq!(results[2]["ruleId"], "pandas/apply-pd-series");
    assert_eq!(results[2]["level"], "warning");
    let r2 = &results[2]["locations"][0]["physicalLocation"]["region"];
    assert_eq!(r2["startLine"], 6);
    assert_eq!(r2["startColumn"], 7);
    assert_eq!(r2["endLine"], 8);
    assert_eq!(r2["endColumn"], 2);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn sarif_encodes_outside_cwd_relative_parent_and_special_stdin_uris() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-sarif-uri-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let sub = tmp.join("pkg dir");
    let other_dir = tmp.join("other");
    fs::create_dir_all(&sub).expect("create sub");
    fs::create_dir_all(&other_dir).expect("create other");

    let file_path = sub.join("café #1.py");
    fs::write(&file_path, "import typing as typing\n").expect("write file");

    let outside_abs = Command::new(bin)
        .current_dir(&other_dir)
        .args([
            "check",
            "--no-config",
            "--select",
            "python/import-alias",
            "--format",
            "sarif",
        ])
        .arg(&file_path)
        .output()
        .expect("run sarif outside cwd abs");
    assert_eq!(outside_abs.status.code(), Some(1));
    let outside_doc: Value = serde_json::from_slice(&outside_abs.stdout).expect("valid sarif");
    assert_valid_sarif_2_1_0(&outside_doc);
    let outside_uri = outside_doc["runs"][0]["results"][0]["locations"][0]["physicalLocation"]
        ["artifactLocation"]["uri"]
        .as_str()
        .expect("outside uri");
    assert!(
        outside_uri.starts_with("file:///")
            && outside_uri.ends_with("pkg%20dir/caf%C3%A9%20%231.py"),
        "expected file:// URI: {outside_uri}"
    );

    // Relative `../` escaping CWD must produce byte-identical SARIF to the absolute path.
    let outside_rel = Command::new(bin)
        .current_dir(&other_dir)
        .args([
            "check",
            "--no-config",
            "--select",
            "python/import-alias",
            "--format",
            "sarif",
            "../pkg dir/café #1.py",
        ])
        .output()
        .expect("run sarif outside cwd rel");
    assert_eq!(outside_rel.status.code(), Some(1));
    assert_eq!(outside_abs.stdout, outside_rel.stdout);

    // Colon in first segment and `?` in virtual stdin path must be percent-encoded per RFC 3986.
    let special_out = run_stdin(
        bin,
        &[
            "check",
            "--no-config",
            "--select",
            "python/import-alias",
            "--format",
            "sarif",
            "--stdin-filename",
            "foo:bar?1.py",
        ],
        b"import typing as typing\n",
    );
    assert_eq!(special_out.status.code(), Some(1));
    let special_doc: Value = serde_json::from_slice(&special_out.stdout).expect("valid sarif");
    assert_valid_sarif_2_1_0(&special_doc);
    assert_eq!(
        special_doc["runs"][0]["results"][0]["locations"][0]["physicalLocation"]["artifactLocation"]
            ["uri"],
        "foo%3Abar%3F1.py"
    );

    // Literal `{` / `}` in SARIF messages must be doubled per OASIS SARIF 2.1.0 §3.11.5.
    let brace_syn = run_stdin(
        bin,
        &["check", "--no-config", "--format", "sarif", "-"],
        b"x = f\"}\"\n",
    );
    assert_eq!(brace_syn.status.code(), Some(1));
    let brace_doc: Value = serde_json::from_slice(&brace_syn.stdout).expect("valid sarif");
    assert_valid_sarif_2_1_0(&brace_doc);
    let syn_msg =
        brace_doc["runs"][0]["invocations"][0]["toolExecutionNotifications"][0]["message"]["text"]
            .as_str()
            .expect("syntax error message");
    assert!(
        syn_msg.contains("}}"),
        "expected doubled closing brace in SARIF message: {syn_msg}"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(unix)]
#[test]
fn sarif_resolves_parent_through_symlink_without_lexical_misattribution() {
    use std::os::unix::fs::symlink;

    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-sarif-symlink-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let work = tmp.join("work");
    let out_sub = tmp.join("out/sub");
    fs::create_dir_all(&work).expect("create work");
    fs::create_dir_all(&out_sub).expect("create out/sub");

    // Clean decoy file at `work/a.py` and offending file at `out/a.py`.
    fs::write(work.join("a.py"), "x = 1\n").expect("write decoy");
    fs::write(tmp.join("out/a.py"), "import typing as typing\n").expect("write real target");
    symlink(&out_sub, work.join("sl")).expect("create symlink");

    let out = Command::new(bin)
        .current_dir(&work)
        .args([
            "check",
            "--no-config",
            "--select",
            "python/import-alias",
            "--format",
            "sarif",
            "sl/../a.py",
        ])
        .output()
        .expect("run sarif via symlink parent");
    assert_eq!(out.status.code(), Some(1));
    let doc: Value = serde_json::from_slice(&out.stdout).expect("valid sarif");
    assert_valid_sarif_2_1_0(&doc);
    let uri = doc["runs"][0]["results"][0]["locations"][0]["physicalLocation"]["artifactLocation"]
        ["uri"]
        .as_str()
        .expect("uri");
    assert!(
        uri.starts_with("file:///") && uri.ends_with("/out/a.py"),
        "symlink parent must resolve to out/a.py, not work/a.py: {uri}"
    );

    // Outside-CWD file reached via a symlinked ancestor must produce byte-identical SARIF for
    // both absolute-via-symlink and relative `../` invocations.
    let link_root = tmp.join("root_link");
    symlink(&tmp, &link_root).expect("create root symlink");
    let via_abs_symlink = Command::new(bin)
        .current_dir(link_root.join("work"))
        .args([
            "check",
            "--no-config",
            "--select",
            "python/import-alias",
            "--format",
            "sarif",
        ])
        .arg(link_root.join("out/a.py"))
        .output()
        .expect("run sarif via symlinked absolute path");
    assert_eq!(via_abs_symlink.status.code(), Some(1));
    assert_eq!(
        via_abs_symlink.stdout, out.stdout,
        "symlinked absolute path must match canonical `../` URI and fingerprint"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn sarif_fingerprints_are_stable_across_line_shifts_and_distinct_for_duplicate_lines() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-sarif-fp-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create tmp");

    let file_a = tmp.join("alpha.py");
    let file_z = tmp.join("zeta.py");
    fs::write(&file_z, "import typing as typing\n").expect("write zeta.py");
    fs::write(
        &file_a,
        "import pandas as pd\na = df['x'].apply(pd.Series)\nb = df['x'].apply(pd.Series)\n",
    )
    .expect("write alpha.py");

    // Pass files in reverse order to verify deterministic output ordering.
    let run1 = Command::new(bin)
        .current_dir(&tmp)
        .args([
            "check",
            "--no-config",
            "--select",
            "pandas/apply-pd-series,python/import-alias",
            "--format",
            "sarif",
            "zeta.py",
            "alpha.py",
        ])
        .output()
        .expect("run 1");
    assert_eq!(run1.status.code(), Some(1));
    let doc1: Value = serde_json::from_slice(&run1.stdout).expect("valid sarif");
    assert_valid_sarif_2_1_0(&doc1);

    let results1 = doc1["runs"][0]["results"].as_array().expect("results");
    assert_eq!(results1.len(), 3);
    assert_eq!(
        results1[0]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
        "alpha.py"
    );
    assert_eq!(
        results1[2]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
        "zeta.py"
    );

    // Shift `zeta.py` content down by 5 lines; fingerprint must stay identical.
    let fp_zeta_before = results1[2]["partialFingerprints"]["primaryLocationLineHash"]
        .as_str()
        .expect("fp zeta")
        .to_string();
    fs::write(&file_z, "\n\n# comment\n\n\nimport typing as typing\n")
        .expect("rewrite shifted zeta.py");

    // Identical lines on lines 2 and 3 of `dup.py` share hash prefix but get `:1` and `:2`.
    let dup_file = tmp.join("dup.py");
    fs::write(
        &dup_file,
        "import pandas as pd\ndf['x'].apply(pd.Series)\ndf['x'].apply(pd.Series)\n",
    )
    .expect("write dup.py");

    let run2 = Command::new(bin)
        .current_dir(&tmp)
        .args([
            "check",
            "--no-config",
            "--select",
            "pandas/apply-pd-series,python/import-alias",
            "--format",
            "sarif",
            "zeta.py",
            "dup.py",
        ])
        .output()
        .expect("run 2");
    assert_eq!(run2.status.code(), Some(1));
    let doc2: Value = serde_json::from_slice(&run2.stdout).expect("valid sarif");
    assert_valid_sarif_2_1_0(&doc2);

    let results2 = doc2["runs"][0]["results"].as_array().expect("results2");
    assert_eq!(results2.len(), 3);
    let fp_dup_1 = results2[0]["partialFingerprints"]["primaryLocationLineHash"]
        .as_str()
        .expect("dup 1");
    let fp_dup_2 = results2[1]["partialFingerprints"]["primaryLocationLineHash"]
        .as_str()
        .expect("dup 2");
    let fp_zeta_after = results2[2]["partialFingerprints"]["primaryLocationLineHash"]
        .as_str()
        .expect("fp zeta after");

    assert_eq!(
        fp_zeta_before, fp_zeta_after,
        "fingerprint must survive line shifts"
    );
    assert_ne!(
        fp_dup_1, fp_dup_2,
        "duplicate lines must get distinct occurrence indices"
    );
    assert_eq!(
        fp_dup_1.split_once(':').map(|(h, _)| h),
        fp_dup_2.split_once(':').map(|(h, _)| h)
    );
    assert!(fp_dup_1.ends_with(":1") && fp_dup_2.ends_with(":2"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn sarif_surfaces_syntax_io_errors_and_fix_warnings_in_invocations() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-sarif-errors-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create tmp");

    let broken = tmp.join("broken.py");
    fs::write(&broken, "x = 1\ndef oops(:\n    pass\n").expect("write broken.py");

    let out = Command::new(bin)
        .current_dir(&tmp)
        .args([
            "check",
            "--no-config",
            "--format",
            "sarif",
            "broken.py",
            "missing.py",
        ])
        .output()
        .expect("run sarif with errors");
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    let doc: Value = serde_json::from_slice(&out.stdout).expect("valid sarif");
    assert_valid_sarif_2_1_0(&doc);
    assert_eq!(
        doc["runs"][0]["invocations"][0]["executionSuccessful"],
        false
    );

    let notifs = doc["runs"][0]["invocations"][0]["toolExecutionNotifications"]
        .as_array()
        .expect("notifications array");
    assert_eq!(notifs.len(), 2, "{doc}");
    assert_eq!(notifs[0]["descriptor"]["id"], "xpx/io-error");
    assert_eq!(notifs[0]["level"], "error");
    assert_eq!(
        notifs[0]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
        "missing.py"
    );
    assert!(
        notifs[0]["locations"][0]["physicalLocation"]
            .get("region")
            .is_none()
    );

    assert_eq!(notifs[1]["descriptor"]["id"], "xpx/syntax-error");
    assert_eq!(notifs[1]["level"], "error");
    assert_eq!(
        notifs[1]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
        "broken.py"
    );
    assert_eq!(
        notifs[1]["locations"][0]["physicalLocation"]["region"]["startLine"],
        2
    );

    // Verify `FixWarning` validates without flipping `executionSuccessful` to false.
    let mut warn_summary = xpx::CheckSummary::default();
    warn_summary.fix_warnings.push(xpx::FixWarning {
        path: PathBuf::from("warn.py"),
        rule: Some("python/import-alias"),
        line: Some(3),
        message: "skipped autofix".to_string(),
    });
    let warn_json = xpx::diagnostic::format_diagnostics(
        &warn_summary,
        xpx::diagnostic::OutputFormat::Sarif,
        false,
    );
    let warn_doc: Value = serde_json::from_str(&warn_json).expect("valid warning sarif");
    assert_valid_sarif_2_1_0(&warn_doc);
    assert_eq!(
        warn_doc["runs"][0]["invocations"][0]["executionSuccessful"],
        true
    );
    let warn_notifs = warn_doc["runs"][0]["invocations"][0]["toolExecutionNotifications"]
        .as_array()
        .expect("warning notifications");
    assert_eq!(warn_notifs.len(), 1);
    assert_eq!(warn_notifs[0]["descriptor"]["id"], "xpx/fix-warning");
    assert_eq!(warn_notifs[0]["level"], "warning");
    assert_eq!(
        warn_notifs[0]["locations"][0]["physicalLocation"]["region"]["startLine"],
        3
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn sarif_with_fix_show_fixes_keeps_stdout_pure_and_rejects_statistics() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-sarif-flags-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create tmp");

    let fix_target = tmp.join("fixable.py");
    fs::write(&fix_target, "import typing as typing\n").expect("write fixable.py");
    let sarif_fix = Command::new(bin)
        .current_dir(&tmp)
        .args([
            "check",
            "--no-config",
            "--select",
            "python/import-alias",
            "--format",
            "sarif",
            "--fix",
            "--show-fixes",
            "fixable.py",
        ])
        .output()
        .expect("run sarif --fix --show-fixes");
    assert_eq!(sarif_fix.status.code(), Some(0));
    let sarif_fix_doc: Value = serde_json::from_slice(&sarif_fix.stdout).expect("pure SARIF");
    assert_valid_sarif_2_1_0(&sarif_fix_doc);
    assert_eq!(sarif_fix_doc["runs"][0]["results"], serde_json::json!([]));
    assert!(
        String::from_utf8_lossy(&sarif_fix.stderr).contains("Fixed 1 issue(s):"),
        "stderr: {}",
        String::from_utf8_lossy(&sarif_fix.stderr)
    );

    let bad_stats = Command::new(bin)
        .args(["check", "--no-config", "--statistics", "--format", "sarif"])
        .arg(&fix_target)
        .output()
        .expect("run statistics sarif");
    assert_eq!(bad_stats.status.code(), Some(2));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn stdin_fix_writes_fixed_source_to_stdout_honoring_config_safety_and_exit_codes() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-stdin-fix-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("pkg")).expect("create pkg");
    fs::create_dir_all(tmp.join("tests")).expect("create tests");

    // Config sets `format = "sarif"` (must NOT break stdin `--fix`!), `per-file-ignores`, and rules.
    fs::write(
        tmp.join("xpx.toml"),
        r#"
format = "sarif"
select = [
    "python/import-alias",
    "pymc/removed-sd-parameter",
    "arch/reindex-is-default",
]

[per-file-ignores]
"tests/**" = ["python/import-alias"]
"#,
    )
    .expect("write xpx.toml");

    // Even when the virtual filename already exists on disk, stdin `--fix` must NEVER modify it.
    let existing = tmp.join("pkg/app.py");
    let disk_sentinel = "# untouched on disk\n";
    fs::write(&existing, disk_sentinel).expect("write existing file");
    let existing_str = existing.to_str().expect("utf8 path");

    let mixed_input = b"\
import typing as typing
import pymc as pm
from arch import arch_model

_ = pm.Normal('x', mu=0, sd=1)
_ = arch_model(y).fit().forecast(horizon=3, reindex=False)
";
    // Safe-only stdin `--fix`: fixes safe issues (`import-alias`, `removed-sd-parameter`),
    // leaves unsafe `arch/reindex-is-default` unfixed, writes ONLY Python to stdout,
    // emits remaining diagnostic + fix summary to stderr, exits 1.
    let safe_out = run_stdin(
        bin,
        &[
            "check",
            "-",
            "--stdin-filename",
            existing_str,
            "--fix",
            "--show-fixes",
        ],
        mixed_input,
    );
    assert_eq!(safe_out.status.code(), Some(1));
    assert_eq!(
        fs::read_to_string(&existing).expect("disk file untouched"),
        disk_sentinel
    );
    let safe_stdout = String::from_utf8_lossy(&safe_out.stdout);
    let expected_safe = "\
import typing
import pymc as pm
from arch import arch_model

_ = pm.Normal('x', mu=0, sigma=1)
_ = arch_model(y).fit().forecast(horizon=3, reindex=False)
";
    assert_eq!(
        safe_stdout, expected_safe,
        "stdout must be pure fixed Python"
    );
    let safe_stderr = String::from_utf8_lossy(&safe_out.stderr);
    assert!(
        safe_stderr.contains("arch/reindex-is-default")
            && safe_stderr.contains("Fixed 2 issue(s):"),
        "expected remaining diagnostic and fix summary on stderr:\n{safe_stderr}"
    );

    // With `--unsafe-fixes`: fixes everything, exits 0, stdout is fully fixed Python.
    let unsafe_out = run_stdin(
        bin,
        &[
            "check",
            "-",
            "--stdin-filename",
            existing_str,
            "--fix",
            "--unsafe-fixes",
        ],
        mixed_input,
    );
    assert_eq!(unsafe_out.status.code(), Some(0));
    let expected_unsafe = "\
import typing
import pymc as pm
from arch import arch_model

_ = pm.Normal('x', mu=0, sigma=1)
_ = arch_model(y).fit().forecast(horizon=3)
";
    assert_eq!(String::from_utf8_lossy(&unsafe_out.stdout), expected_unsafe);
    assert_eq!(
        fs::read_to_string(&existing).expect("still untouched"),
        disk_sentinel
    );

    // With `--exit-zero` on safe-only fix with unfixed unsafe diagnostic: still exits 0.
    let ez_out = run_stdin(
        bin,
        &[
            "check",
            "-",
            "--stdin-filename",
            existing_str,
            "--fix",
            "--exit-zero",
        ],
        mixed_input,
    );
    assert_eq!(ez_out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&ez_out.stdout), expected_safe);

    // `per-file-ignores` skips `python/import-alias` under `tests/**`.
    let virtual_test = tmp.join("tests/test_sample.py");
    let virtual_test_str = virtual_test.to_str().expect("utf8 path");
    let ignored_out = run_stdin(
        bin,
        &["check", "-", "--stdin-filename", virtual_test_str, "--fix"],
        b"import typing as typing\n",
    );
    assert_eq!(ignored_out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&ignored_out.stdout),
        "import typing as typing\n"
    );
    assert!(!virtual_test.exists());

    // Bare `- --fix` without `--stdin-filename` and empty input work cleanly.
    let bare_out = run_stdin(
        bin,
        &[
            "check",
            "--no-config",
            "--select",
            "python/import-alias",
            "--fix",
            "-",
        ],
        b"import typing as typing\n",
    );
    assert_eq!(bare_out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&bare_out.stdout), "import typing\n");

    let empty_out = run_stdin(bin, &["check", "--no-config", "--fix", "-"], b"");
    assert_eq!(empty_out.status.code(), Some(0));
    assert_eq!(empty_out.stdout, b"");

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn stdin_fix_preserves_syntax_errors_and_validates_notebooks_and_flags() {
    let bin = env!("CARGO_BIN_EXE_xpx");

    // Syntax error on stdin `--fix`: stdout preserves original source unchanged (never wipes
    // editor buffers!), stderr reports syntax error, exits 1 even with `--exit-zero`.
    let broken_src = b"def broken(:\n    pass\n";
    let syn_out = run_stdin(
        bin,
        &[
            "check",
            "--no-config",
            "-",
            "--stdin-filename",
            "broken.py",
            "--fix",
            "--exit-zero",
        ],
        broken_src,
    );
    assert_eq!(syn_out.status.code(), Some(1));
    assert_eq!(syn_out.stdout, broken_src);
    assert!(
        String::from_utf8_lossy(&syn_out.stderr).contains("syntax error"),
        "stderr: {}",
        String::from_utf8_lossy(&syn_out.stderr)
    );

    // Empty v4 notebooks pass through byte-for-byte. Unsupported versions remain IO errors.
    for nb in ["notebook.ipynb", "NOTEBOOK.IPYNB"] {
        let args = ["check", "--no-config", "-", "--stdin-filename", nb, "--fix"];
        let valid = br#"{"cells": [], "metadata": {}, "nbformat": 4, "nbformat_minor": 5}"#;
        let clean = run_stdin(bin, &args, valid);
        assert_eq!(clean.status.code(), Some(0));
        assert_eq!(clean.stdout, valid);

        let unsupported = br#"{"cells": [], "metadata": {}, "nbformat": 3, "nbformat_minor": 0}"#;
        let rejected = run_stdin(bin, &args, unsupported);
        assert_eq!(rejected.status.code(), Some(2));
        assert_eq!(rejected.stdout, b"");
        assert!(String::from_utf8_lossy(&rejected.stderr).contains("io error"));
    }

    // Invalid UTF-8 on stdin `--fix`: empty stdout, IO error on stderr, exit 2.
    let bad_utf8 = run_stdin(bin, &["check", "--no-config", "-", "--fix"], &[0xff, 0xfe]);
    assert_eq!(bad_utf8.status.code(), Some(2));
    assert_eq!(bad_utf8.stdout, b"");

    // Representative end-to-end rejection checks (full flag matrix is covered in CLI unit tests).
    for invalid in [
        vec!["check", "--no-config", "-", "--fix", "--format", "sarif"],
        vec!["check", "--no-config", "-", "--fix", "--diff"],
    ] {
        let out = run_stdin(bin, &invalid, b"x = 1\n");
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for {invalid:?}"
        );
    }

    // Explicit `--format concise` with stdin `--fix` renders remaining diagnostics to stderr.
    let concise_out = run_stdin(
        bin,
        &[
            "check",
            "--no-config",
            "--select",
            "arch/reindex-is-default",
            "-",
            "--stdin-filename",
            "model.py",
            "--fix",
            "--format",
            "concise",
        ],
        b"from arch import arch_model\narch_model(y).fit().forecast(horizon=3, reindex=False)\n",
    );
    assert_eq!(concise_out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&concise_out.stdout),
        "from arch import arch_model\narch_model(y).fit().forecast(horizon=3, reindex=False)\n"
    );
    assert!(
        String::from_utf8_lossy(&concise_out.stderr)
            .contains("model.py:2:41: [arch/reindex-is-default]"),
        "stderr: {}",
        String::from_utf8_lossy(&concise_out.stderr)
    );
}

#[cfg(unix)]
#[test]
fn stdin_fix_flushes_stdout_and_survives_unwritable_stderr() {
    if !std::path::Path::new("/dev/full").exists() {
        return;
    }
    let bin = env!("CARGO_BIN_EXE_xpx");

    let full_out = fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .expect("open /dev/full for stdout");
    let mut child = Command::new(bin)
        .args([
            "check",
            "--no-config",
            "--select",
            "python/import-alias",
            "--fix",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::from(full_out))
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn stdout /dev/full");
    {
        let mut stdin = child.stdin.take().expect("stdin");
        let _ = stdin.write_all(b"import typing as typing");
    }
    let status = child.wait().expect("wait stdout /dev/full");
    assert_eq!(status.code(), Some(2), "ENOSPC on stdout flush must exit 2");

    let broken_src = b"def broken(:\n    pass\n";
    let full_err = fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .expect("open /dev/full for stderr");
    let mut err_child = Command::new(bin)
        .args(["check", "--no-config", "--fix", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::from(full_err))
        .spawn()
        .expect("spawn stderr /dev/full");
    {
        let mut stdin = err_child.stdin.take().expect("stdin");
        let _ = stdin.write_all(broken_src);
    }
    let err_res = err_child.wait_with_output().expect("wait stderr /dev/full");
    assert_eq!(err_res.status.code(), Some(1));
    assert_eq!(err_res.stdout, broken_src);
}
