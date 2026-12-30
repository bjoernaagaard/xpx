use std::collections::BTreeSet;
use std::fs::{self, FileType};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use toml::{Table, Value};

fn repo_path(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(path)
}

fn read_repo_file(path: &str) -> String {
    fs::read_to_string(repo_path(path)).unwrap_or_else(|error| panic!("read {path}: {error}"))
}

fn read_toml(path: &str) -> Table {
    read_repo_file(path)
        .parse()
        .unwrap_or_else(|error| panic!("parse {path}: {error}"))
}

fn assert_keys(table: &Table, expected: &[&str], label: &str) {
    let actual: BTreeSet<_> = table.keys().map(String::as_str).collect();
    let expected: BTreeSet<_> = expected.iter().copied().collect();
    assert_eq!(actual, expected, "unexpected keys in {label}");
}

fn assert_manifest_table(parent: &Table, key: &str, expected: &Table, label: &str) {
    let actual = parent
        .get(key)
        .and_then(Value::as_table)
        .unwrap_or_else(|| panic!("Cargo.toml must contain [{label}]"));
    let actual_keys: BTreeSet<_> = actual.keys().collect();
    let expected_keys: BTreeSet<_> = expected.keys().collect();
    assert_eq!(
        actual_keys, expected_keys,
        "unexpected keys in Cargo.toml [{label}]"
    );
    for (key, value) in expected {
        assert_eq!(&actual[key], value, "unexpected Cargo.toml [{label}].{key}");
    }
}

#[test]
fn cargo_dependencies() {
    let expected: Table = r#"
anyhow = "1.0"
clap = { version = "4.6", features = ["derive"] }
globset = "0.4"
ignore = "0.4"
rayon = "1.12"
ruff_annotate_snippets = "=0.0.25"
ruff_diagnostics = "=0.0.25"
ruff_python_ast = "=0.0.25"
ruff_python_codegen = "=0.0.25"
ruff_python_edits = "=0.0.25"
ruff_python_importer = "=0.0.25"
ruff_python_index = "=0.0.25"
ruff_python_parser = "=0.0.25"
ruff_python_semantic = "=0.0.25"
ruff_python_trivia = "=0.0.25"
ruff_source_file = "=0.0.25"
ruff_text_size = "=0.0.25"
rustc-hash = "2.1"
serde = { version = "1.0", features = ["derive"] }
serde_json = "1.0"
toml = { version = "1.2", default-features = false, features = ["std", "parse", "serde"] }
"#
    .parse()
    .unwrap();
    assert_manifest_table(
        &read_toml("Cargo.toml"),
        "dependencies",
        &expected,
        "dependencies",
    );
}

#[test]
fn cargo_targets() {
    let manifest = read_toml("Cargo.toml");
    assert_keys(
        &manifest,
        &["package", "bin", "dependencies", "profile", "lints"],
        "Cargo.toml",
    );

    let package = manifest["package"]
        .as_table()
        .expect("Cargo.toml [package] must be a table");
    assert_keys(
        package,
        &[
            "name",
            "version",
            "edition",
            "default-run",
            "rust-version",
            "license",
            "description",
            "repository",
        ],
        "Cargo.toml [package]",
    );
    for key in ["name", "default-run"] {
        assert_eq!(
            package[key].as_str(),
            Some("xpx"),
            "Cargo.toml [package].{key}"
        );
    }

    let expected: Table = "[[bin]]\nname = \"xpx\"\npath = \"src/main.rs\""
        .parse()
        .unwrap();
    assert_eq!(
        manifest["bin"], expected["bin"],
        "Cargo.toml must declare only the xpx binary at src/main.rs"
    );
}

#[test]
fn cargo_profiles() {
    let expected: Table = r#"
[dev]
debug = "line-tables-only"

[dev.package."*"]
debug = false

[release]
lto = "fat"
codegen-units = 1
strip = true
"#
    .parse()
    .unwrap();
    assert_manifest_table(&read_toml("Cargo.toml"), "profile", &expected, "profile");
}

#[test]
fn cargo_lints() {
    let manifest = read_toml("Cargo.toml");
    let lints = manifest["lints"]
        .as_table()
        .expect("Cargo.toml [lints] must be a table");
    assert_keys(lints, &["rust", "clippy"], "Cargo.toml [lints]");

    let expected: Table = r#"
[rust]
unsafe_code = "forbid"
unused_must_use = "deny"
rust_2018_idioms = { level = "warn", priority = -1 }

[clippy]
all = { level = "deny", priority = -1 }
pedantic = { level = "warn", priority = -1 }
cognitive_complexity = "warn"
allow_attributes = "warn"
allow_attributes_without_reason = "warn"
unwrap_used = "warn"
panic_in_result_fn = "warn"
dbg_macro = "warn"
todo = "warn"
string_add = "warn"
clone_on_ref_ptr = "warn"
redundant_clone = "warn"
print_stdout = "warn"
print_stderr = "warn"
missing_errors_doc = "allow"
missing_panics_doc = "allow"
must_use_candidate = "allow"
enum_glob_use = "allow"
match_same_arms = "allow"
similar_names = "allow"
single_match_else = "allow"
"#
    .parse()
    .unwrap();
    for (key, label) in [("rust", "lints.rust"), ("clippy", "lints.clippy")] {
        assert_manifest_table(lints, key, expected[key].as_table().unwrap(), label);
    }
}

#[test]
fn lock_packages() {
    const DENIED_NAMES: &[&str] = &[
        "criterion",
        "git2",
        "gix",
        "pep440_rs",
        "pep508_rs",
        "ruff_db",
        "ruff_notebook",
        "salsa",
        "similar",
        "version-ranges",
    ];
    const DENIED_PREFIXES: &[&str] = &["gix-", "lsp-", "lsp_", "salsa-", "ty-", "ty_"];

    let lock = read_toml("Cargo.lock");
    let packages = lock
        .get("package")
        .and_then(Value::as_array)
        .filter(|packages| !packages.is_empty())
        .expect("Cargo.lock must contain a nonempty [[package]] array");
    let mut denied = BTreeSet::new();
    for (index, package) in packages.iter().enumerate() {
        let name = package
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                panic!(
                    "Cargo.lock package record {} must have a string name",
                    index + 1
                )
            });
        if DENIED_NAMES.contains(&name)
            || DENIED_PREFIXES
                .iter()
                .any(|prefix| name.starts_with(prefix))
        {
            denied.insert(name);
        }
    }
    assert!(
        denied.is_empty(),
        "denied packages in Cargo.lock: {denied:?}"
    );
}

fn file_type(path: &Path) -> Option<FileType> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Some(metadata.file_type()),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => panic!("inspect {}: {error}", path.display()),
    }
}

fn directory_entries(path: &Path) -> Vec<PathBuf> {
    assert!(
        file_type(path).is_some_and(|kind| kind.is_dir()),
        "{} must be a real directory",
        path.display()
    );
    let mut entries: Vec<_> = fs::read_dir(path)
        .unwrap_or_else(|error| panic!("list {}: {error}", path.display()))
        .map(|entry| {
            entry
                .unwrap_or_else(|error| panic!("read entry in {}: {error}", path.display()))
                .path()
        })
        .collect();
    entries.sort_unstable();
    entries
}

#[test]
fn one_integration_crate() {
    let mut roots = Vec::new();
    for entry in directory_entries(&repo_path("tests")) {
        let kind = file_type(&entry).unwrap_or_else(|| panic!("missing {}", entry.display()));
        assert!(
            !kind.is_symlink(),
            "{} must not be a symlink",
            entry.display()
        );
        let (candidate, kind) = if kind.is_dir() {
            let main = entry.join("main.rs");
            let Some(kind) = file_type(&main) else {
                continue;
            };
            (main, kind)
        } else if entry.extension().is_some_and(|extension| extension == "rs") {
            (entry, kind)
        } else {
            continue;
        };
        assert!(
            kind.is_file(),
            "{} must be a regular file",
            candidate.display()
        );
        roots.push(candidate);
    }
    assert_eq!(
        roots,
        [repo_path("tests/it/main.rs")],
        "Cargo must discover exactly one integration crate"
    );

    for implicit_target in ["build.rs", "benches", "examples"] {
        assert!(
            file_type(&repo_path(implicit_target)).is_none(),
            "implicit Cargo target path {implicit_target} is not allowed"
        );
    }
}

fn assert_layout(path: &Path, files: &[&str], dirs: &[&str]) {
    let mut expected: Vec<_> = files
        .iter()
        .chain(dirs)
        .map(|name| path.join(name))
        .collect();
    expected.sort_unstable();
    assert_eq!(
        directory_entries(path),
        expected,
        "unexpected entries in {}",
        path.display()
    );

    for name in files {
        assert!(
            file_type(&path.join(name)).is_some_and(|kind| kind.is_file()),
            "{}/{name} must be a regular file",
            path.display()
        );
    }
    for name in dirs {
        assert!(
            file_type(&path.join(name)).is_some_and(|kind| kind.is_dir()),
            "{}/{name} must be a real directory",
            path.display()
        );
    }
}

#[test]
fn core_layout() {
    assert_layout(
        &repo_path("src"),
        &[
            "checker.rs",
            "cli.rs",
            "config.rs",
            "diagnostic.rs",
            "edits.rs",
            "lib.rs",
            "main.rs",
            "registry.rs",
            "semantic_driver.rs",
            "suppression.rs",
        ],
        &["rules"],
    );
}

#[test]
fn clippy_limits() {
    assert!(
        file_type(&repo_path(".clippy.toml")).is_none(),
        "do not shadow clippy.toml with .clippy.toml"
    );
    let config = read_toml("clippy.toml");
    assert_keys(
        &config,
        &[
            "too-many-lines-threshold",
            "cognitive-complexity-threshold",
            "too-many-arguments-threshold",
            "max-fn-params-bools",
            "allow-unwrap-in-tests",
            "allow-print-in-tests",
        ],
        "clippy.toml",
    );
    for (key, min, max) in [
        ("too-many-lines-threshold", 1, 120),
        ("cognitive-complexity-threshold", 1, 25),
        ("too-many-arguments-threshold", 1, 6),
        ("max-fn-params-bools", 0, 1),
    ] {
        let value = config[key].as_integer();
        assert!(
            value.is_some_and(|n| (min..=max).contains(&n)),
            "clippy.toml {key} must be an integer in {min}..={max}, got {:?}",
            config[key]
        );
    }
    for key in ["allow-unwrap-in-tests", "allow-print-in-tests"] {
        assert_eq!(
            config[key].as_bool(),
            Some(true),
            "clippy.toml {key} must be true"
        );
    }
}

#[test]
fn workflow_identity() {
    assert!(
        file_type(&repo_path(".github")).is_some_and(|kind| kind.is_dir()),
        ".github must be a real directory"
    );
    assert_layout(
        &repo_path(".github/workflows"),
        &["ci.yml", "release.yml"],
        &[],
    );

    // Pin the reviewed workflows rather than parsing a subset of Actions YAML.
    for (path, approved_blob) in [
        (
            ".github/workflows/ci.yml",
            "da42b70172a82341eb50a187d6a7845190ea0f6e",
        ),
        (
            ".github/workflows/release.yml",
            "f1122f61dc717797a400deef045e51a75fe4d161",
        ),
    ] {
        let contents = read_repo_file(path).replace("\r\n", "\n");
        assert_eq!(
            git_blob_id(&contents),
            approved_blob,
            "{path} differs from its reviewed workflow"
        );
    }
}

fn git_blob_id(contents: &str) -> String {
    let mut git = Command::new("git")
        .args(["hash-object", "--stdin"])
        .current_dir(repo_path(""))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("Git is required to verify workflow identity");
    git.stdin
        .take()
        .expect("git stdin must be piped")
        .write_all(contents.as_bytes())
        .expect("write workflow bytes to git hash-object");
    let output = git.wait_with_output().expect("wait for git hash-object");
    assert!(
        output.status.success(),
        "git hash-object failed: {}",
        output.status
    );
    String::from_utf8(output.stdout)
        .expect("git blob ID must be UTF-8")
        .trim_end()
        .to_owned()
}
