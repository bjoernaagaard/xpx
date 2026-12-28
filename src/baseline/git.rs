//! Read a commit without checking it out. Git supplies rename pairs and the
//! tracked inventory, while normal xpx discovery supplies working-tree targets.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, ensure};
use rustc_hash::FxHashMap;

use super::{Checked, Counts, Targets, absolute, fingerprints, relative, scopes};
use crate::references::ReferenceExtractFlags;
use crate::{CheckOptions, check_source_with_options};

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .context("failed to run git for --since")?;
    ensure!(
        output.status.success(),
        "git {} failed: {}",
        args[0],
        String::from_utf8_lossy(&output.stderr).trim_end()
    );
    String::from_utf8(output.stdout).context("expected UTF-8 output from git")
}

pub(super) fn root(dir: &Path) -> Result<PathBuf> {
    let path =
        git(dir, &["rev-parse", "--show-toplevel"]).context("--since requires a Git repository")?;
    Ok(PathBuf::from(path.strip_suffix('\n').unwrap_or(&path)))
}

pub(super) struct Revision {
    commit: String,
    tracked: BTreeSet<String>,
    changed: BTreeSet<String>,
    renamed: BTreeMap<String, String>,
    moved: BTreeSet<String>,
}

impl Revision {
    pub(super) fn load(root: &Path, reference: &str) -> Result<Self> {
        ensure!(!reference.trim().is_empty(), "empty Git ref for --since");
        let commit = git(
            root,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{reference}^{{commit}}"),
            ],
        )
        .with_context(|| format!("invalid Git ref {reference:?} for --since"))?;
        let commit = commit.trim().to_owned();
        ensure!(
            matches!(commit.len(), 40 | 64) && commit.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid Git ref {reference:?} for --since"
        );
        let tree = git(root, &["ls-tree", "-rz", "--name-only", &commit, "--"])?;
        let tracked = tree.split_terminator('\0').map(str::to_owned).collect();
        let diff = git(
            root,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--find-renames",
                "--name-status",
                "-z",
                &commit,
                "--",
            ],
        )?;
        let mut fields = diff.split_terminator('\0');
        let mut changed = BTreeSet::new();
        let mut renamed = BTreeMap::new();
        let mut moved = BTreeSet::new();
        while let Some(status) = fields.next() {
            let from = fields.next().context("missing path in git diff")?;
            if status.starts_with(['R', 'C']) {
                let to = fields
                    .next()
                    .context("missing rename destination in git diff")?;
                renamed.insert(to.to_owned(), from.to_owned());
                if status.starts_with('R') {
                    moved.insert(from.to_owned());
                }
            }
            if !status.starts_with('C') {
                changed.insert(from.to_owned());
            }
        }
        Ok(Self {
            commit,
            tracked,
            changed,
            renamed,
            moved,
        })
    }

    fn show(&self, root: &Path, path: &str) -> Result<String> {
        git(
            root,
            &[
                "show",
                "--no-textconv",
                &format!("{}:{path}", self.commit),
                "--",
            ],
        )
        .with_context(|| format!("cannot read {path:?} at {}", self.commit))
    }

    pub(super) fn was_deleted(&self, root: &Path, path: &Path) -> bool {
        absolute(path)
            .and_then(|p| relative(root, &p))
            .is_ok_and(|rel| {
                self.changed.contains(&rel) && self.tracked.contains(&rel) && !path.exists()
            })
    }

    pub(super) fn counts(
        &self,
        targets: &Targets,
        options: &CheckOptions,
        checked: &[Checked<'_>],
    ) -> Result<Counts> {
        let mut prior = options.clone();
        let cross_file = options.config.has_docstring_reference_paths()
            && options
                .rule_set
                .is_enabled(&crate::rules::python::source_derived_name::RULE);
        if cross_file {
            prior.config = options.config.with_fresh_references();
            self.seed_references(targets, &prior)?;
        }
        let mut counts = Counts::new();
        let mut consumed = BTreeSet::new();
        for file in checked {
            let path = &file.relative;
            let old = self.renamed.get(path).unwrap_or(path);
            // After "git mv a b", a newly created untracked a cannot also
            // claim b's prior findings, even when only a was requested.
            if !self.tracked.contains(old) || (path == old && self.moved.contains(path)) {
                continue;
            }
            consumed.insert(old);
            // A clean tracked file under identical settings has exactly the same
            // multiset. No subprocess or second check is needed for that file.
            if old == path
                && !self.changed.contains(path)
                && !(cross_file && prior.config.matches_name_path(file.path))
            {
                for entry in &file.entries {
                    *counts.entry(entry.fingerprint.clone()).or_default() += 1;
                }
            } else {
                self.add_file(&targets.root, old, path, &prior, &mut counts)?;
            }
        }
        for old in self.changed.intersection(&self.tracked) {
            if !consumed.contains(old)
                && !targets.files.contains(old)
                && targets.includes(old, &prior.config)
            {
                self.add_file(&targets.root, old, old, &prior, &mut counts)?;
            }
        }
        Ok(counts)
    }

    fn add_file(
        &self,
        root: &Path,
        old: &str,
        path: &str,
        options: &CheckOptions,
        counts: &mut Counts,
    ) -> Result<()> {
        // An unchanged name target may need re-evaluation under the old
        // reference corpus. Its bytes are already available locally.
        let source = if self.changed.contains(old) {
            self.show(root, old)?
        } else {
            std::fs::read_to_string(root.join(old))
                .with_context(|| format!("cannot read {old:?}"))?
        };
        let (mut result, scopes) =
            scopes::with_scopes(|| check_source_with_options(&source, &root.join(old), options));
        if let Some(err) = result.io_error {
            anyhow::bail!("cannot check {old:?} at {}: {}", self.commit, err.message);
        }
        for entry in fingerprints(path, &mut result, &scopes) {
            *counts.entry(entry.fingerprint).or_default() += 1;
        }
        Ok(())
    }

    // Sibling docstrings can introduce a source-derived name in untouched code.
    // Seed a separate reference cache using the old corpus, even for narrow checks.
    fn seed_references(&self, targets: &Targets, options: &CheckOptions) -> Result<()> {
        let config = &options.config;
        let refs = config.references();
        let mut files = config.reference_python_files_map();
        files.retain(|p, _| {
            p.strip_prefix(&targets.root).is_err()
                || relative(&targets.root, p).is_ok_and(|k| self.tracked.contains(&k))
        });
        let mut sources = FxHashMap::default();
        for old in self.changed.intersection(&self.tracked) {
            let path = targets.root.join(old);
            if !path.exists() {
                let matches = |paths: &[PathBuf]| {
                    paths.iter().any(|dir| {
                        let dir = config.project_root().join(dir);
                        path == dir
                            || (path.starts_with(&dir)
                                && matches!(
                                    path.extension().and_then(|s| s.to_str()),
                                    Some("py" | "pyi")
                                )
                                && !config.is_excluded_entry(&path, &dir, false))
                    })
                };
                let flags = ReferenceExtractFlags {
                    acronyms: matches(&refs.title_acronym_paths),
                    surnames: matches(&refs.surname_reference_paths),
                };
                if flags.acronyms || flags.surnames {
                    files.insert(path.clone(), flags);
                }
            }
            if files.contains_key(&path) {
                sources.insert(path, self.show(&targets.root, old)?);
            }
        }
        let borrowed = sources
            .iter()
            .map(|(p, s)| (p.clone(), s.as_str()))
            .collect();
        config.init_references_with_sources_map(&files, &borrowed);
        Ok(())
    }
}
