//! Compare counted structural fingerprints before rendering and exit gating.
mod git;
mod scopes;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::config::{Config, resolve_existing_or_lexical};
use crate::diagnostic::canonicalize_existing_ancestor;
use crate::registry::{META_RULES, Severity, all_rules};
use crate::{CheckOptions, CheckSummary, FileCheckResult, collect_python_files_with_config};
pub(crate) use scopes::capture_scopes;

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

#[derive(Deserialize, Serialize, Eq, PartialEq, Ord, PartialOrd)]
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

type Counts = BTreeMap<Fingerprint, usize>;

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
    if fs::symlink_metadata(path).is_ok() {
        ensure!(
            path.is_file() && !path.is_symlink(),
            "expected a regular baseline file"
        );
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

struct Targets {
    root: PathBuf,
    paths: Vec<PathBuf>,
    files: BTreeSet<String>,
    types: ignore::types::Types,
}

impl Targets {
    fn new(paths: &[PathBuf], config: &Config, since: bool) -> Result<Self> {
        let paths = paths
            .iter()
            .map(|p| absolute(p))
            .collect::<Result<Vec<_>>>()?;
        let mut common = paths[0].as_path();
        while !common.is_dir() || !paths.iter().all(|p| p.starts_with(common)) {
            common = common.parent().context("no common check root")?;
        }
        let root = if since {
            git::root(common)?
        } else if let Some(root) = common.ancestors().find(|dir| dir.join(".git").exists()) {
            root.to_owned()
        } else if let project = absolute(config.project_root())?
            && common.starts_with(&project)
        {
            // With no config the project root is empty, so this anchors
            // narrowed checks to the same working directory as a full scan.
            project
        } else {
            common.to_owned()
        };
        Ok(Self {
            root,
            paths,
            files: BTreeSet::new(),
            types: crate::python_file_types()?,
        })
    }

    /// Missing files can't be enumerated by the working-tree walk.
    fn includes(&self, path: &str, config: &Config) -> bool {
        if self.files.contains(path) {
            return true;
        }
        let full = self.root.join(path);
        if full.exists() {
            return false;
        }
        self.paths.iter().any(|target| {
            if full == *target {
                return true;
            }
            self.discoverable(&full, target, config)
        })
    }

    fn discoverable(&self, full: &Path, root: &Path, config: &Config) -> bool {
        full.strip_prefix(root).is_ok_and(|rel| {
            self.types.matched(rel, false).is_whitelist()
                && !rel
                    .iter()
                    .any(|part| part.as_encoded_bytes().starts_with(b"."))
                && !config.is_excluded_entry(full, root, false)
                && !self.ignored(full)
        })
    }

    // A walker never reaches a negation inside an ignored directory. Test
    // each component against the rules in effect on the way down.
    fn ignored(&self, path: &Path) -> bool {
        use ignore::gitignore::{Gitignore, GitignoreBuilder};
        let git = self.root.join(".git");
        let mut rules = Vec::new();
        let info = git.join("info/exclude");
        if info.is_file() {
            let mut builder = GitignoreBuilder::new(&self.root);
            builder.add(info);
            if let Ok(excludes) = builder.build() {
                rules.push(excludes);
            }
        }
        let mut dir = self.root.clone();
        for part in path.strip_prefix(&self.root).into_iter().flatten() {
            for name in [".gitignore", ".ignore"] {
                let file = dir.join(name);
                if file.is_file() && (name == ".ignore" || git.exists()) {
                    rules.push(Gitignore::new(file).0);
                }
            }
            dir.push(part);
            if rules
                .iter()
                .rev()
                .map(|r| r.matched(&dir, dir != path))
                .find(|m| !m.is_none())
                .is_some_and(|m| m.is_ignore())
            {
                return true;
            }
        }
        false
    }

    fn counts(
        &self,
        snapshot: Snapshot,
        options: &CheckOptions,
        checked: &[Checked<'_>],
    ) -> Counts {
        let visible: BTreeSet<_> = checked
            .iter()
            .flat_map(|f| f.entries.iter().map(|e| &e.fingerprint))
            .collect();
        let mut counts = Counts::new();
        let rules: BTreeMap<_, _> = all_rules()
            .iter()
            .chain(META_RULES.iter())
            .map(|&r| (r.id, r))
            .collect();
        for entry in snapshot.entries {
            let key = entry.fingerprint;
            if !self.includes(&key.path, &options.config) {
                continue;
            }
            // The current severity controls matching. Stored severities only
            // affect which unmatched entries are eligible for pruning.
            if !visible.contains(&key)
                && let Some(rule) = rules.get(key.rule.as_str())
            {
                let enabled = options
                    .config
                    .rule_set_for_path(&options.rule_set, &self.root.join(&key.path));
                let selected = if rule.pack == crate::registry::Pack::Xpx {
                    enabled.is_meta_rule_enabled(rule)
                } else {
                    enabled.is_enabled(rule)
                };
                if !selected
                    || !options
                        .config
                        .effective_severity(rule, entry.severity)
                        .meets(options.min_severity)
                {
                    continue;
                }
            }
            *counts.entry(key).or_default() += 1;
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
            let key = &entries
                .next()
                .expect("each checked diagnostic has a fingerprint")
                .fingerprint;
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
        let mut options = options.clone();
        options.capture_sources = true;
        let (_, cache) = crate::precollect_overlapping_references(&files, &options);
        let mut checked = files
            .par_iter()
            .map(|path| {
                let rel = relative(&targets.root, &absolute(path)?)?;
                let (mut result, scopes) =
                    scopes::with_scopes(|| crate::check_path_with_cache(path, &options, &cache));
                let entries = fingerprints(&rel, &mut result, &scopes);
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
                .map(|file| file.relative.clone()),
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
            let mut counts = match (git, snapshot) {
                (Some(rev), _) => rev.counts(&targets, &options, &checked)?,
                (_, Some(snapshot)) => targets.counts(snapshot, &options, &checked),
                _ => bail!("expected a baseline or Git revision"),
            };
            let mut report = compare(&mut checked, &mut counts);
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
