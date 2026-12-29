//! Compare counted structural fingerprints before rendering and exit gating.
pub(crate) mod git;
mod scopes;

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::config::{Config, resolve_existing_or_lexical};
use crate::diagnostic::canonicalize_existing_ancestor;
use crate::registry::{META_RULES, Severity, all_rules};
use crate::{CheckOptions, CheckSummary, FileCheckResult, collect_python_files_with_config};
pub(crate) use scopes::{
    capture_canonical, capture_policy_target, capture_scopes, historical, recording_snapshot,
};

#[derive(Debug, clap::Args)]
pub struct BaselineArgs {
    /// Save visible diagnostics as JSON and exit 0. Only replace a valid baseline after a successful scan
    #[arg(long, value_name="PATH", conflicts_with_all=["baseline", "since", "fix", "diff"])]
    pub write_baseline: Option<PathBuf>,

    /// Report and gate only findings absent from a saved JSON baseline
    #[arg(long, value_name="PATH", conflicts_with_all=["since", "fix", "diff"])]
    baseline: Option<PathBuf>,

    /// Warn about stale entries in the checked scope without changing the baseline
    #[arg(long, requires = "baseline")]
    prune_baseline: bool,

    /// Report and gate only findings introduced since a Git commit (includes untracked files)
    #[arg(long, value_name="GIT_REF", conflicts_with_all=["fix", "diff"])]
    since: Option<String>,
}

#[derive(Debug, Default, Serialize)]
pub struct Comparison {
    new: usize,
    unchanged: usize,
    resolved: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

impl fmt::Display for Comparison {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} new, {} unchanged, {} resolved.",
            self.new, self.unchanged, self.resolved
        )
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(deny_unknown_fields)]
struct Fingerprint {
    path: String,
    rule: String,
    qualname: String,
    hash: String,
}

#[derive(Clone, Deserialize, Serialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(deny_unknown_fields)]
struct Entry {
    fingerprint: Fingerprint,
    #[serde(deserialize_with = "read_severity")]
    severity: Severity,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u32,
    entries: Vec<Entry>,
}

// Keep separate counts for each effective severity within a fingerprint.
// A warning must never consume a new error, regardless of source order.
type Counts = BTreeMap<Entry, usize>;

fn fingerprints(path: &str, result: &mut FileCheckResult, scopes: &scopes::Scopes) -> Vec<Entry> {
    if result.diagnostics.is_empty() {
        return Vec::new();
    }
    let source = result
        .source
        .as_deref()
        .expect("baseline checks capture the source of every diagnostic");
    let mut name = scopes.names();
    result
        .diagnostics
        .sort_by_key(|d| (d.range.start(), d.rule.id));
    result
        .diagnostics
        .iter()
        .map(|d| {
            let hash = scopes.snippet_hash(d, source);
            Entry {
                fingerprint: Fingerprint {
                    path: path.to_owned(),
                    rule: d.rule.id.to_owned(),
                    qualname: name(d.range),
                    hash: format!("{hash:016x}"),
                },
                severity: d.severity,
            }
        })
        .collect()
}

fn read_severity<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Severity, D::Error> {
    clap::ValueEnum::from_str(&String::deserialize(deserializer)?, false)
        .map_err(serde::de::Error::custom)
}

fn read_snapshot(path: &Path) -> Result<Snapshot> {
    // Serde also accepts positional arrays for structs. Only the versioned
    // JSON object is a baseline, particularly when replacing an existing file.
    let bytes = fs::read(path)?;
    ensure!(
        bytes.trim_ascii_start().starts_with(b"{"),
        "expected a JSON baseline object"
    );
    let snapshot: Snapshot = serde_json::from_slice(&bytes)?;
    ensure!(
        snapshot.version == 1,
        "unsupported baseline version {}",
        snapshot.version
    );
    for entry in &snapshot.entries {
        let key = &entry.fingerprint;
        ensure!(
            !key.path.split('/').any(|p| matches!(p, "" | "." | ".."))
                && !key.path.contains('\0')
                && Path::new(&key.path)
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
                && !key.rule.is_empty()
                && key.hash.len() == 16
                && key
                    .hash
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            "invalid baseline entry"
        );
    }
    Ok(snapshot)
}

fn write_snapshot(path: &Path, mut entries: Vec<Entry>) -> Result<()> {
    // Never truncate a source file, a symlink target or a malformed baseline.
    if let Ok(meta) = fs::symlink_metadata(path) {
        ensure!(meta.is_file(), "expected a regular baseline file");
        read_snapshot(path).context("refusing to overwrite an invalid baseline")?;
    }
    entries.sort_unstable();
    let tmp = path.with_added_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&tmp)?;
    let result = (|| {
        serde_json::to_writer_pretty(
            &mut file,
            &Snapshot {
                version: 1,
                entries,
            },
        )?;
        file.write_all(b"\n")?;
        drop(file);
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

fn absolute(path: &Path) -> Result<PathBuf> {
    let path = resolve_existing_or_lexical(&std::env::current_dir()?.join(path));
    Ok(canonicalize_existing_ancestor(&path).unwrap_or(path))
}

// A replacement directory link may hide the deletion of a file at the
// same relative path. Snapshot keys always name canonical files.
fn still_present(path: &Path) -> bool {
    path.is_file() && fs::canonicalize(path).is_ok_and(|p| p == path)
}

fn relative(root: &Path, path: &Path) -> Result<String> {
    let relative = path
        .strip_prefix(root)
        .with_context(|| format!("{} is outside {}", path.display(), root.display()))?;
    let text = relative.to_str().context("baseline paths must be UTF-8")?;
    Ok(if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.to_owned()
    })
}

// Match the walker's repository-wide filters once, including a linked
// worktree's shared info/exclude. Portable baselines do not require Git.
fn repository_ignores(root: &Path) -> Vec<Gitignore> {
    let git = root.join(".git");
    if !git.exists() {
        return Vec::new();
    }
    let mut rules = vec![Gitignore::global().0];
    let common = if git.is_file() {
        fs::read_to_string(&git).ok().and_then(|line| {
            let dir = root.join(line.lines().next()?.strip_prefix("gitdir: ")?);
            let common = fs::read_to_string(dir.join("commondir")).ok()?;
            Some(dir.join(common.lines().next()?))
        })
    } else {
        Some(git)
    };
    if let Some(dir) = common {
        let mut builder = GitignoreBuilder::new(root);
        builder.add(dir.join("info/exclude"));
        if let Ok(excludes) = builder.build() {
            rules.push(excludes);
        }
    }
    rules
}

struct Targets<'a> {
    ignores: Vec<Gitignore>,
    parent_ignores: Vec<Gitignore>,
    root: PathBuf,
    paths: Vec<(PathBuf, &'a Path)>,
    // Portable keys are canonical. Per-file ignores use the walker's spelling.
    files: BTreeMap<String, &'a Path>,
    types: ignore::types::Types,
}

impl<'a> Targets<'a> {
    fn new(inputs: &'a [PathBuf], config: &Config, since: bool) -> Result<Self> {
        let paths = inputs
            .iter()
            .map(|p| absolute(p).map(|physical| (physical, p.as_path())))
            .collect::<Result<Vec<_>>>()?;
        let mut common = paths[0].0.as_path();
        while !common.is_dir() || !paths.iter().all(|(p, _)| p.starts_with(common)) {
            common = common.parent().context("no common check root")?;
        }
        let root = if since {
            git::root(common)?
        } else if let Some(root) = common.ancestors().find(|dir| dir.join(".git").exists()) {
            root.to_owned()
        } else if let project = absolute(config.project_root())?
            && common.starts_with(&project)
        {
            project
        } else if let cwd = absolute(Path::new("."))?
            && common.starts_with(&cwd)
        {
            // An explicit config may live outside the tree being checked.
            cwd
        } else {
            common.to_owned()
        };
        Ok(Self {
            ignores: repository_ignores(&root),
            parent_ignores: root
                .ancestors()
                .skip(1)
                .map(|dir| dir.join(".ignore"))
                .filter(|file| file.is_file())
                .map(|file| Gitignore::new(file).0)
                .collect(),
            root,
            paths,
            files: BTreeMap::new(),
            types: crate::python_file_types()?,
        })
    }

    // Rules can inspect parent directory names. Preserve the spelling the
    // walker would have used even when the file no longer exists.
    fn historical_path(&self, full: &Path, config: &Config) -> Option<PathBuf> {
        let mut first = None;
        for (physical, input) in &self.paths {
            let Ok(suffix) = full.strip_prefix(physical) else {
                continue;
            };
            let candidate = if suffix.as_os_str().is_empty() {
                input.to_path_buf()
            } else {
                let Some(candidate) = self.discoverable(physical, input, suffix, config) else {
                    continue;
                };
                candidate
            };
            if [full, &candidate].iter().any(|path| {
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("ipynb"))
            }) {
                return Some(candidate);
            }
            first.get_or_insert(candidate);
        }
        first
    }

    // A rename can originate outside the requested directories. An explicit
    // file shares its parent's filters with its predecessor, including the
    // spelling of directory links. Never retry an excluded path at repo scope.
    fn predecessor(&self, old: &Path, new: &Path, config: &Config) -> Option<PathBuf> {
        if self.paths.iter().any(|(root, _)| old.starts_with(root)) {
            return self.historical_path(old, config);
        }
        let mut sibling = false;
        for (physical, input) in &self.paths {
            if physical == new
                && let (Some(parent), Some(dir)) = (physical.parent(), input.parent())
                && let Ok(rel) = old.strip_prefix(parent)
            {
                sibling = true;
                if let Some(path) = self.discoverable(parent, dir, rel, config) {
                    return Some(path);
                }
            }
        }
        if sibling {
            return None;
        }
        self.discoverable(
            &self.root,
            &self.root,
            old.strip_prefix(&self.root).ok()?,
            config,
        )
    }

    fn discoverable(
        &self,
        physical: &Path,
        input: &Path,
        rel: &Path,
        config: &Config,
    ) -> Option<PathBuf> {
        let candidate = input.join(rel);
        (self.types.matched(rel, false).is_whitelist()
            && !config.is_excluded_entry(&candidate, input, false)
            && !self.ignored(&physical.join(rel), physical))
        .then_some(candidate)
    }

    // A walker never reaches a negation inside an ignored directory. Test
    // each component against the rules in effect on the way down.
    fn ignored(&self, path: &Path, walk_root: &Path) -> bool {
        let mut ignores = Vec::new();
        let mut gitignores = Vec::new();
        let mut dir = self.root.clone();
        for part in path.strip_prefix(&self.root).into_iter().flatten() {
            let file = dir.join(".ignore");
            if file.is_file() {
                ignores.push(Gitignore::new(file).0);
            }
            let file = dir.join(".gitignore");
            if !self.ignores.is_empty() && file.is_file() {
                gitignores.push(Gitignore::new(file).0);
            }
            dir.push(part);
            // .ignore has priority over even a more deeply nested .gitignore.
            // A hidden directory is walked only when an ignore file re-includes
            // it. Python files are selected by type, so hidden ones are walked.
            if !walk_root.starts_with(&dir)
                && ignores
                    .iter()
                    .rev()
                    .chain(&self.parent_ignores)
                    .chain(gitignores.iter().rev())
                    .chain(self.ignores.iter().rev())
                    .map(|r| r.matched(&dir, dir != path))
                    .find(|m| !m.is_none())
                    .map_or(
                        dir != path && part.as_encoded_bytes().starts_with(b"."),
                        |m| m.is_ignore(),
                    )
            {
                return true;
            }
        }
        false
    }

    fn counts(&self, snapshot: Snapshot, options: &CheckOptions) -> Counts {
        let mut counts = Counts::new();
        let rules: BTreeMap<_, _> = all_rules()
            .iter()
            .chain(META_RULES.iter())
            .copied()
            .chain(options.config.policies.iter().flat_map(|p| p.rules()))
            .map(|r| (r.id, r))
            .collect();
        for mut entry in snapshot.entries {
            let key = &entry.fingerprint;
            let historical;
            let path = if let Some(&path) = self.files.get(&key.path) {
                path
            } else {
                let full = self.root.join(&key.path);
                if still_present(&full) {
                    continue;
                }
                let Some(input) = self.historical_path(&full, &options.config) else {
                    continue;
                };
                historical = input;
                &historical
            };
            if let Some(rule) = rules.get(key.rule.as_str()) {
                entry.severity = options.config.effective_severity(rule, entry.severity);
                let enabled = options.config.rule_set_for_path(&options.rule_set, path);
                let selected = if rule.pack == crate::registry::Pack::Xpx {
                    enabled.is_meta_rule_enabled(rule)
                } else {
                    enabled.is_enabled(rule)
                };
                if !selected {
                    continue;
                }
            }
            if entry.severity.meets(options.min_severity) {
                *counts.entry(entry).or_default() += 1;
            }
        }
        counts
    }
}

struct Checked<'a> {
    relative: String,
    path: &'a Path,
    result: FileCheckResult,
    entries: Vec<Entry>,
}

impl Checked<'_> {
    fn valid(&self) -> bool {
        self.result.io_error.is_none() && self.result.syntax_error.is_none()
    }
}

fn compare(checked: &mut [Checked<'_>], counts: &mut Counts) -> Comparison {
    let mut report = Comparison::default();
    for file in checked {
        let mut entries = file.entries.iter();
        file.result.diagnostics.retain(|_| {
            let key = entries
                .next()
                .expect("each checked diagnostic has a fingerprint");
            if let Some(count) = counts.get_mut(key)
                && *count > 0
            {
                *count -= 1;
                report.unchanged += 1;
                false
            } else {
                report.new += 1;
                true
            }
        });
    }
    report.resolved = counts.values().sum();
    report
}

impl BaselineArgs {
    pub fn active(&self) -> bool {
        self.write_baseline.is_some() || self.baseline.is_some() || self.since.is_some()
    }

    pub fn check(&self, paths: &[PathBuf], options: &CheckOptions) -> Result<CheckSummary> {
        crate::in_pool(options, || self.check_inner(paths, options))
    }

    fn check_inner(&self, paths: &[PathBuf], options: &CheckOptions) -> Result<CheckSummary> {
        ensure!(
            !paths.is_empty() && !options.fix && options.fix_output != crate::FixOutput::Diff,
            "baseline checks require read-only disk inputs"
        );
        let mut targets = Targets::new(paths, &options.config, self.since.is_some())?;
        let git = self
            .since
            .as_deref()
            .map(|s| git::Revision::load(&targets.root, s))
            .transpose()?;
        let snapshot = self
            .baseline
            .as_deref()
            .map(|p| {
                read_snapshot(p).with_context(|| format!("cannot read baseline {}", p.display()))
            })
            .transpose()?;
        let (files, mut errors) = collect_python_files_with_config(paths, &options.config)?;
        if let Some(rev) = &git {
            errors.retain(|e| !rev.was_deleted(&targets.root, &e.path));
        }
        // A failed input cannot establish that its old findings were resolved.
        targets
            .paths
            .retain(|(_, input)| !errors.iter().any(|e| e.path == *input));
        let mut options = crate::options_with_fresh_references(options).into_owned();
        options.capture_sources = true;
        // Save the rule variant's intrinsic severity, but show and filter by
        // the configured one. Reapply the current overrides on every read.
        let recording = self.write_baseline.is_some() && !options.config.rules().is_empty();
        let mode = if recording {
            scopes::Mode::Record
        } else {
            scopes::Mode::Compare
        };
        let minimum = options.min_severity;
        if recording {
            options.min_severity = Severity::Hint;
        }
        let (_, cache) = crate::precollect_overlapping_references(&files, &options);
        let session = crate::Session::new(&options, &files);
        #[cfg(feature = "typed")]
        let session = session.prepare_workspace(git.as_ref().map(|_| targets.root.as_path()))?;
        let mut checked = files
            .par_iter()
            .map(|path| {
                let rel = relative(&targets.root, &absolute(path)?)?;
                let (mut result, scopes) = scopes::with_scopes(mode, || {
                    crate::check_path_with_cache(path, &options, &cache, &session)
                });
                if recording {
                    result.diagnostics.retain_mut(|d| {
                        if d.rule.pack == crate::registry::Pack::Xpx {
                            d.severity = d.rule.severity;
                        }
                        options
                            .config
                            .effective_severity(d.rule, d.severity)
                            .meets(minimum)
                    });
                }
                let entries = fingerprints(&rel, &mut result, &scopes);
                if recording {
                    for d in &mut result.diagnostics {
                        d.severity = options.config.effective_severity(d.rule, d.severity);
                    }
                }
                Ok(Checked {
                    relative: rel,
                    path,
                    result,
                    entries,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        targets.files.extend(
            checked
                .iter()
                .filter(|file| file.valid())
                .map(|file| (file.relative.clone(), file.path)),
        );

        let mut comparison = None;
        if let Some(path) = self.write_baseline.as_deref() {
            if errors.is_empty() && checked.iter().all(Checked::valid) {
                if let Ok(output) = fs::canonicalize(path) {
                    ensure!(
                        !files
                            .iter()
                            .any(|p| fs::canonicalize(p).is_ok_and(|src| src == output)),
                        "refusing to overwrite an input file with a baseline"
                    );
                }
                let entries = checked
                    .iter_mut()
                    .flat_map(|f| std::mem::take(&mut f.entries))
                    .collect();
                write_snapshot(path, entries)
                    .with_context(|| format!("cannot write baseline {}", path.display()))?;
            }
        } else {
            let (mut counts, resolved) = match (git, snapshot) {
                (Some(rev), _) => rev.counts(&mut targets, &options, &checked)?,
                (_, Some(snapshot)) => (targets.counts(snapshot, &options), 0),
                _ => bail!("expected a baseline or Git revision"),
            };
            let mut report = compare(&mut checked, &mut counts);
            report.resolved += resolved;
            if self.prune_baseline && report.resolved > 0 {
                report.warning = Some(format!(
                    "{} stale baseline entries. Review and regenerate with --write-baseline.",
                    report.resolved
                ));
            }
            comparison = Some(report);
        }
        let results = checked
            .into_iter()
            .map(|f| (f.path.to_owned(), f.result))
            .collect();
        let mut summary = crate::summarize(results, errors);
        summary.comparison = comparison;
        Ok(summary)
    }
}

#[cfg(all(test, feature = "typed"))]
mod typed_tests {
    use std::process::Command;

    use super::*;
    use crate::types::engine::tests::{Project, options};

    fn git(root: &Path, args: &[&str]) {
        let output = Command::new("git")
            .current_dir(root)
            .args([
                "-c",
                "user.name=xpx",
                "-c",
                "user.email=xpx@example.org",
                "-c",
                "commit.gpgSign=false",
            ])
            .args(args)
            .output()
            .expect("git");
        assert!(output.status.success(), "{output:?}");
    }

    fn comparison() -> BaselineArgs {
        BaselineArgs {
            since: Some("HEAD".into()),
            baseline: None,
            prune_baseline: false,
            write_baseline: None,
        }
    }

    #[test]
    fn unchanged_consumer_uses_dependencies_from_each_revision() {
        let project = Project::new();
        let root = &project.0;
        git(root, &["init", "-q"]);
        let consumer = root.join("consumer.py");
        let dependency = root.join("factory.py");
        let deep = " + 1".repeat(2000);
        fs::write(
            &consumer,
            format!("import polars\nfrom factory import frame\nobserve(frame)\nx = 0{deep}\n"),
        )
        .expect("consumer");
        let since = comparison();
        let mut options = options();
        options.config = Config::default_with_root(root);
        let hit = "import polars as pl\nframe = pl.LazyFrame()\n";
        let miss = "frame = 42\n";
        for (old, new, introduced, resolved) in [(miss, hit, 1, 0), (hit, miss, 0, 1)] {
            fs::write(&dependency, old).expect("old dependency");
            git(root, &["add", "."]);
            git(root, &["commit", "-qm", "base"]);
            fs::write(&dependency, new).expect("change only the unselected dependency");
            for jobs in [1, 3] {
                options.jobs = jobs;
                let summary = since
                    .check(std::slice::from_ref(&consumer), &options)
                    .expect("compare");
                assert!(summary.io_errors.is_empty(), "{:?}", summary.io_errors);
                let report = summary.comparison.expect("comparison");
                assert_eq!(
                    (report.new, report.unchanged, report.resolved),
                    (introduced, 0, resolved)
                );
                assert_eq!(summary.diagnostics.len(), introduced);
            }
        }
    }

    #[test]
    fn since_finds_repository_src_outside_a_configured_subproject() {
        let project = Project::new();
        let root = &project.0;
        git(root, &["init", "-q"]);
        for name in ["scripts", "src", "subproject"] {
            fs::create_dir(root.join(name)).expect("project layout");
        }
        let consumer = root.join("scripts/run.py");
        fs::write(
            &consumer,
            "import polars\nfrom factory import frame\nobserve(frame)\n",
        )
        .expect("consumer");
        fs::write(
            root.join("src/factory.py"),
            "import polars as pl\nframe = pl.LazyFrame()\n",
        )
        .expect("factory");
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "base"]);
        let mut opts = options();
        opts.config = Config::default_with_root(&root.join("subproject"));
        let summary = comparison().check(&[consumer], &opts).expect("comparison");
        assert!(summary.io_errors.is_empty(), "{:?}", summary.io_errors);
        let report = summary.comparison.expect("counts");
        assert_eq!((report.new, report.unchanged, report.resolved), (0, 1, 0));
    }

    #[test]
    fn since_includes_ignored_modules_but_excludes_ordinary_untracked_modules() {
        let project = Project::new();
        let root = &project.0;
        git(root, &["init", "-q"]);
        let consumer = root.join("consumer.py");
        fs::write(root.join(".gitignore"), "/generated.py\n").expect("ignore file");
        fs::write(&consumer, "import polars\nimport generated, today\nobserve(generated.frame)\nobserve(today.frame)\n").expect("consumer");
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "base"]);
        for (name, new) in [("generated.py", 0), ("today.py", 1)] {
            fs::write(
                root.join(name),
                "import polars as pl\nframe = pl.LazyFrame()\n",
            )
            .expect("module");
            let summary = comparison()
                .check(std::slice::from_ref(&consumer), &options())
                .expect("comparison");
            assert!(summary.io_errors.is_empty(), "{:?}", summary.io_errors);
            let report = summary.comparison.expect("counts");
            assert_eq!((report.new, report.unchanged, report.resolved), (new, 1, 0));
        }
    }

    #[cfg(unix)]
    #[test]
    fn since_resolves_committed_link_to_ignored_module() {
        use std::os::unix::fs::symlink;
        let project = Project::new();
        let root = &project.0;
        git(root, &["init", "-q"]);
        fs::write(
            root.join(".gitignore"),
            "/generated.py\n/implementation.py\n",
        )
        .expect("ignore file");
        fs::write(
            root.join("generated.py"),
            "import polars as pl\nframe = pl.LazyFrame()\n",
        )
        .expect("generated module");
        let consumer = root.join("consumer.py");
        fs::write(
            &consumer,
            "import polars\nfrom factory import frame\nobserve(frame)\n",
        )
        .expect("consumer");
        let link = root.join("factory.py");
        symlink("generated.py", &link).expect("alias");
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "base"]);
        let counts = || {
            let result = comparison()
                .check(std::slice::from_ref(&consumer), &options())
                .expect("comparison");
            assert!(result.io_errors.is_empty(), "{:?}", result.io_errors);
            let report = result.comparison.expect("counts");
            (report.new, report.unchanged, report.resolved)
        };
        assert_eq!(counts(), (0, 1, 0));
        let generated = root.join("generated.py");
        fs::rename(&generated, root.join("implementation.py")).expect("move generated file");
        symlink("implementation.py", &generated).expect("ignored alias");
        assert_eq!(counts(), (0, 1, 0));
        fs::remove_file(&link).expect("remove committed alias");
        fs::write(&link, "frame = 1\n").expect("replace alias");
        assert_eq!(counts(), (0, 0, 1));
    }

    #[cfg(unix)]
    #[test]
    fn since_excludes_ignored_files_below_replaced_committed_links() {
        let project = Project::new();
        let root = &project.0;
        git(root, &["init", "-q"]);
        fs::write(root.join(".gitignore"), "gen.py\n").expect("ignore file");
        fs::write(
            root.join("module.py"),
            "import polars as pl\nframe = pl.LazyFrame()\n",
        )
        .expect("module");
        let alias = root.join("factory.py");
        std::os::unix::fs::symlink("module.py", &alias).expect("committed link");
        let consumer = root.join("consumer.py");
        fs::write(
            &consumer,
            "import polars\nfrom factory import frame\nobserve(frame)\n",
        )
        .expect("consumer");
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "base"]);
        fs::remove_file(&alias).expect("remove link");
        fs::create_dir(&alias).expect("replacement directory");
        fs::write(alias.join("gen.py"), "pass\n").expect("ignored child");
        let result = comparison()
            .check(&[consumer], &options())
            .expect("compare");
        assert!(result.io_errors.is_empty(), "{:?}", result.io_errors);
        let report = result.comparison.expect("counts");
        assert_eq!((report.new, report.unchanged, report.resolved), (0, 0, 1));
    }

    #[cfg(unix)]
    #[test]
    fn since_resolves_committed_links_inside_external_directories() {
        use std::os::unix::fs::symlink;
        let project = Project::new();
        let root = &project.0.join("repo");
        fs::create_dir(root).expect("repo");
        git(root, &["init", "-q"]);
        fs::write(root.join(".gitignore"), "/generated/\n").expect("ignore directory");
        for name in ["generated", "vendor", "../shared"] {
            let dir = root.join(name);
            fs::create_dir(&dir).expect("external directory");
            fs::write(
                dir.join("factory.py"),
                "import polars as pl\nframe = pl.LazyFrame()\n",
            )
            .expect("module");
        }
        let vendor = &root.join("vendor");
        git(vendor, &["init", "-q"]);
        git(vendor, &["add", "."]);
        git(vendor, &["commit", "-qm", "vendor"]);
        symlink("generated/factory.py", root.join("factory.py")).expect("ignored module");
        symlink("vendor/factory.py", root.join("vendored.py")).expect("submodule file");
        symlink("../shared", root.join("shared")).expect("outside directory");
        let consumer = root.join("consumer.py");
        fs::write(
            &consumer,
            concat!(
                "import polars, factory, vendored, shared.factory\n",
                "observe(factory.frame)\nobserve(vendored.frame)\nobserve(shared.factory.frame)\n",
            ),
        )
        .expect("consumer");
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "base"]);
        let mut opts = options();
        opts.config = Config::default_with_root(root);
        let result = comparison().check(&[consumer], &opts).expect("compare");
        assert!(result.io_errors.is_empty(), "{:?}", result.io_errors);
        let report = result.comparison.expect("counts");
        assert_eq!((report.new, report.unchanged, report.resolved), (0, 3, 0));

        // If a cycle exhausts resolution, an unresolved link is never Python source.
        let revision = git::Revision::load(root, "HEAD").expect("revision");
        let snapshot = revision.snapshot(root).expect("snapshot");
        let link = root.join("factory.py");
        let path = ruff_db::system::SystemPath::from_std_path(&link).expect("UTF-8");
        assert_eq!(
            snapshot.read(path).expect_err("raw symlink text").kind(),
            std::io::ErrorKind::NotFound
        );
    }

    #[test]
    fn since_uses_an_unchanged_submodule_as_an_external_dependency() {
        let project = Project::new();
        let root = &project.0;
        git(root, &["init", "-q"]);
        let dependency = root.join("vendor");
        fs::create_dir(&dependency).expect("submodule");
        git(&dependency, &["init", "-q"]);
        let module = dependency.join("__init__.py");
        fs::write(&module, "import polars as pl\nframe = pl.LazyFrame()\n").expect("package");
        git(&dependency, &["add", "."]);
        git(&dependency, &["commit", "-qm", "dependency"]);
        let consumer = root.join("consumer.py");
        fs::write(
            &consumer,
            "import polars\nfrom vendor import frame\nobserve(frame)\n",
        )
        .expect("consumer");
        git(root, &["add", "vendor", "consumer.py"]);
        git(root, &["commit", "-qm", "base"]);
        let summary = comparison()
            .check(&[consumer], &options())
            .expect("comparison");
        assert!(summary.io_errors.is_empty(), "{:?}", summary.io_errors);
        let report = summary.comparison.expect("counts");
        assert_eq!((report.new, report.unchanged, report.resolved), (0, 1, 0));
    }

    #[test]
    fn since_uses_selected_environment_and_deleted_script_siblings() {
        let project = Project::new();
        let root = &project.0;
        git(root, &["init", "-q"]);
        let scripts = root.join("scripts");
        fs::create_dir(&scripts).expect("scripts");
        let consumer = scripts.join("run.py");
        fs::write(
            &consumer,
            "import polars\nfrom factory import frame\nobserve(frame)\n",
        )
        .expect("script");
        fs::write(
            scripts.join("factory.py"),
            "from installed_factory import frame as frame\n",
        )
        .expect("local factory");
        let stub = "import polars as pl\nframe: pl.LazyFrame\n";
        let project_stub = root.join("project_stub.pyi");
        fs::write(&project_stub, stub).expect("committed stub");
        #[cfg(unix)]
        {
            fs::write(root.join("other.pyi"), "frame: int\n").expect("other stub");
            std::os::unix::fs::symlink("project_stub.pyi", root.join("current.pyi"))
                .expect("committed link");
        }
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "base"]);
        // This interpreter is deliberately inside the repo and absent from the commit.
        let env = root.join("venv");
        let site = env.join(if cfg!(windows) {
            "Lib/site-packages"
        } else {
            "lib/python3.12/site-packages"
        });
        fs::create_dir_all(&site).expect("site-packages");
        fs::write(
            env.join("pyvenv.cfg"),
            "home = /usr/bin\nversion = 3.12.4\n",
        )
        .expect("metadata");
        let installed = site.join("installed_factory.pyi");
        fs::write(&installed, stub).expect("installed module");
        let mut opts = options();
        opts.config = Config::default_with_root(root);
        opts.python = Some(env);
        let counts = || {
            let result = comparison()
                .check(std::slice::from_ref(&consumer), &opts)
                .expect("compare");
            assert!(result.io_errors.is_empty(), "{:?}", result.io_errors);
            let report = result.comparison.expect("counts");
            (report.new, report.unchanged, report.resolved)
        };
        assert_eq!(counts(), (0, 1, 0));
        #[cfg(unix)]
        {
            fs::remove_file(&installed).expect("replace with editable install");
            let relative = site
                .strip_prefix(root)
                .expect("venv in project")
                .components()
                .map(|_| "..")
                .collect::<PathBuf>()
                .join("project_stub.pyi");
            std::os::unix::fs::symlink(relative, &installed).expect("editable install");
            fs::write(&project_stub, "frame: int\n").expect("edit working tree");
            assert_eq!(counts(), (0, 0, 1));
            fs::remove_file(&project_stub).expect("dangling editable install");
            assert_eq!(counts(), (0, 0, 1));
            fs::write(&project_stub, stub).expect("restore working tree");

            // Follow the external chain only as far as the checkout. The next
            // link was retargeted after the commit and differs on each side.
            fs::remove_file(&installed).expect("replace link");
            std::os::unix::fs::symlink("external.pyi", &installed).expect("first hop");
            std::os::unix::fs::symlink(root.join("current.pyi"), site.join("external.pyi"))
                .expect("second hop");
            fs::remove_file(root.join("current.pyi")).expect("replace committed link");
            std::os::unix::fs::symlink("other.pyi", root.join("current.pyi")).expect("retarget");
            assert_eq!(counts(), (0, 0, 1));
        }
        fs::remove_dir_all(&scripts).expect("delete scripts");
        assert_eq!(counts(), (0, 0, 1));
    }

    #[cfg(unix)]
    #[test]
    fn since_indexes_directory_aliases_after_file_links_and_skips_non_utf8_destinations() {
        use std::os::unix::{ffi::OsStrExt, fs::symlink};
        let project = Project::new();
        let root = &project.0;
        git(root, &["init", "-q"]);
        fs::create_dir(root.join("zzz")).expect("symlink-only directory");
        fs::write(
            root.join("factory.py"),
            "import polars as pl\nframe = pl.LazyFrame()\n",
        )
        .expect("factory");
        fs::create_dir(root.join("real")).expect("real directory");
        symlink("../factory.py", root.join("real/__init__.py")).expect("file alias");
        symlink("../real", root.join("zzz/sub")).expect("nested directory alias");
        symlink("zzz", root.join("alias")).expect("directory alias");
        symlink(std::ffi::OsStr::from_bytes(b"\xff"), root.join("broken")).expect("non-UTF-8 link");
        let consumer = root.join("consumer.py");
        fs::write(
            &consumer,
            "import polars\nfrom alias.sub import frame\nobserve(frame)\n",
        )
        .expect("consumer");
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "base"]);
        let summary = comparison()
            .check(&[consumer], &options())
            .expect("compare");
        assert!(summary.io_errors.is_empty(), "{:?}", summary.io_errors);
        let report = summary.comparison.expect("counts");
        assert_eq!((report.new, report.unchanged, report.resolved), (0, 1, 0));
    }

    #[cfg(unix)]
    #[test]
    fn since_resolves_committed_module_symlinks_before_live_retargeting() {
        use std::os::unix::fs::symlink;
        let project = Project::new();
        let root = &project.0;
        git(root, &["init", "-q"]);
        let consumer = root.join("consumer.py");
        let link = root.join("factory.py");
        fs::write(
            &consumer,
            "import polars\nfrom factory import frame\nobserve(frame)\n",
        )
        .expect("script");
        fs::write(
            root.join("implementation.py"),
            "import polars as pl\nframe = pl.LazyFrame()\n",
        )
        .expect("implementation");
        fs::write(root.join("other.py"), "frame = 42\n").expect("other");
        symlink("implementation.py", &link).expect("link");
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "base"]);
        let opts = options();
        for expected in [(0, 1, 0), (0, 0, 1)] {
            if expected.2 == 1 {
                fs::remove_file(&link).expect("remove link");
                symlink("other.py", &link).expect("retarget");
            }
            let summary = comparison()
                .check(std::slice::from_ref(&consumer), &opts)
                .expect("compare");
            assert!(summary.io_errors.is_empty(), "{:?}", summary.io_errors);
            let report = summary.comparison.expect("counts");
            assert_eq!((report.new, report.unchanged, report.resolved), expected);
        }
    }
}
