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

fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let output = Command::new("git")
        // Hook environments may point at a different worktree or index.
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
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
    Ok(output.stdout)
}

pub(super) fn root(dir: &Path) -> Result<PathBuf> {
    let path =
        git(dir, &["rev-parse", "--show-toplevel"]).context("--since requires a Git repository")?;
    let path = std::str::from_utf8(&path)?;
    absolute(Path::new(path.strip_suffix('\n').unwrap_or(path)))
}

// Keep "../" for a sibling directory so parent names outside the repository
// can't affect path-sensitive rules.
fn relative_to_cwd(path: &Path) -> Result<PathBuf> {
    let cwd = absolute(Path::new("."))?;
    let mut up = PathBuf::new();
    for dir in cwd.ancestors() {
        if let Ok(rest) = path.strip_prefix(dir) {
            return Ok(up.join(rest));
        }
        up.push("..");
    }
    Ok(path.to_owned())
}

pub(super) struct Revision {
    commit: String,
    tracked: BTreeSet<String>,
    changed: BTreeSet<String>,
    converted: BTreeSet<String>,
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
        let commit = std::str::from_utf8(&commit)?.trim().to_owned();
        ensure!(
            matches!(commit.len(), 40 | 64) && commit.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid Git ref {reference:?} for --since"
        );
        let tree = git(root, &["ls-tree", "-rz", &commit, "--"])?;
        // Decode paths individually. Unrelated non-UTF-8 names must not
        // invalidate the inventory or desynchronize rename fields.
        let tracked = tree
            .split(|&b| b == 0)
            // Regular files only. A symlink stores link text and a gitlink
            // refers to another repository's commit.
            .filter(|entry| entry.starts_with(b"100"))
            .filter_map(|entry| std::str::from_utf8(entry).ok()?.split_once('\t'))
            .map(|(_, path)| path.to_owned())
            .collect();
        let diff = git(
            root,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--find-renames",
                "-l1000",
                "--name-status",
                "-z",
                &commit,
                "--",
            ],
        )?;
        let mut fields = diff.split(|&b| b == 0).filter(|p| !p.is_empty());
        let mut changed = BTreeSet::new();
        let mut renamed = BTreeMap::new();
        let mut moved = BTreeSet::new();
        let mut added = false;
        let mut deleted = false;
        while let Some(status) = fields.next() {
            added |= status[0] == b'A';
            deleted |= status[0] == b'D';
            let from = std::str::from_utf8(fields.next().context("missing path in git diff")?);
            if matches!(status[0], b'R' | b'C') {
                let to = std::str::from_utf8(
                    fields
                        .next()
                        .context("missing rename destination in git diff")?,
                );
                if let (Ok(from), Ok(to)) = (from, to) {
                    renamed.insert(to.to_owned(), from.to_owned());
                }
            }
            if let Ok(from) = from
                && status[0] != b'C'
            {
                if status[0] == b'R' {
                    moved.insert(from.to_owned());
                }
                changed.insert(from.to_owned());
            }
        }
        // Git diff can omit real edits on assume-unchanged (lowercase)
        // and skip-worktree (S) paths. Leave absent sparse files alone.
        let index = git(root, &["ls-files", "-v", "-z", "--"])?;
        for item in index.split(|&b| b == 0) {
            if let [tag, b' ', name @ ..] = item
                && (tag.is_ascii_lowercase() || *tag == b'S')
                && let Ok(path) = std::str::from_utf8(name)
                && (!tag.eq_ignore_ascii_case(&b'S') || root.join(path).is_file())
            {
                changed.insert(path.to_owned());
            }
        }
        // Clean filters can remove code (e.g. development notebook cells).
        // Ask Git for paths with content conversions even when the diff is clean.
        let converted = git(
            root,
            &[
                "ls-files",
                "-z",
                &format!("--with-tree={commit}"),
                "--",
                ":(exclude,attr:!filter !working-tree-encoding !ident)",
            ],
        )?;
        let converted: BTreeSet<_> = converted
            .split(|&b| b == 0)
            .filter(|name| !name.is_empty())
            .filter_map(|name| std::str::from_utf8(name).ok())
            .map(str::to_owned)
            .collect();
        changed.extend(converted.iter().filter(|p| root.join(p).is_file()).cloned());
        let mut revision = Self {
            commit,
            tracked,
            changed,
            converted,
            renamed,
            moved,
        };
        if added && deleted {
            revision.recover_staged_moves(root)?;
        }
        Ok(revision)
    }

    // Large unstaged edits (including an updated LFS pointer) can obscure
    // an exact git mv in the index. Only fill gaps in the working-tree diff.
    fn recover_staged_moves(&mut self, root: &Path) -> Result<()> {
        let diff = git(
            root,
            &[
                "diff",
                "--cached",
                "--no-ext-diff",
                "--no-textconv",
                "--find-renames=100%",
                "--diff-filter=R",
                "--name-status",
                "-z",
                &self.commit,
                "--",
            ],
        )?;
        let mut fields = diff.split(|&b| b == 0);
        while let (Some(b"R100"), Some(from), Some(to)) =
            (fields.next(), fields.next(), fields.next())
        {
            if let (Ok(from), Ok(to)) = (std::str::from_utf8(from), std::str::from_utf8(to))
                && self.changed.contains(from)
                && self.changed.contains(to)
                && !self.renamed.contains_key(to)
                && self.moved.insert(from.to_owned())
            {
                self.renamed.insert(to.to_owned(), from.to_owned());
            }
        }
        Ok(())
    }

    fn show(&self, root: &Path, path: &str) -> Result<Option<String>> {
        let object = format!("{}:{path}", self.commit);
        // Compare checkout content on both sides, including LFS notebooks
        // whose raw blobs are only pointers. Git applies configured filters.
        let bytes = if self.converted.contains(path) {
            git(root, &["cat-file", "--filters", &object])
        } else {
            git(root, &["show", "--no-textconv", &object, "--"])
        }
        .with_context(|| format!("cannot read {path:?} at {}", self.commit))?;
        // Invalid historical input has no comparable diagnostics. A Git
        // failure above is still fatal, as are errors in the current file.
        Ok(String::from_utf8(bytes).ok())
    }

    pub(super) fn was_deleted(&self, root: &Path, path: &Path) -> bool {
        absolute(path)
            .and_then(|p| relative(root, &p))
            .is_ok_and(|rel| {
                !path.exists()
                    && self
                        .changed
                        .intersection(&self.tracked)
                        .any(|old| Path::new(old).starts_with(&rel))
            })
    }

    pub(super) fn counts(
        &self,
        targets: &Targets<'_>,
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
            if !file.valid() || (old != path && !targets.rename_source(old, path, &prior.config)) {
                continue;
            }
            // A clean tracked file under identical settings has exactly the same
            // multiset. No subprocess or second check is needed for that file.
            if old == path
                && !self.changed.contains(path)
                && !(cross_file && prior.config.matches_name_path(file.path))
            {
                for entry in &file.entries {
                    *counts.entry(entry.clone()).or_default() += 1;
                }
            } else {
                self.add_file(targets, old, Some(file), &prior, &mut counts)?;
            }
        }
        for old in self.changed.intersection(&self.tracked) {
            if !consumed.contains(old)
                && !targets.files.contains_key(old)
                && targets.includes(old, &prior.config)
            {
                self.add_file(targets, old, None, &prior, &mut counts)?;
            }
        }
        Ok(counts)
    }

    fn add_file(
        &self,
        targets: &Targets<'_>,
        old: &str,
        current: Option<&Checked<'_>>,
        options: &CheckOptions,
        counts: &mut Counts,
    ) -> Result<()> {
        let root = &targets.root;
        // An unchanged name target may need re-evaluation under the old
        // reference corpus. Its bytes are already available locally.
        let source = if self.changed.contains(old) {
            let Some(text) = self.show(root, old)? else {
                return Ok(());
            };
            text
        } else {
            std::fs::read_to_string(root.join(old))
                .with_context(|| format!("cannot read {old:?}"))?
        };
        // Path-sensitive rules must see the same spelling on both sides.
        let original = root.join(old);
        let path = current.map_or(old, |file| file.relative.as_str());
        let spelling = targets.historical_path(&original);
        let sibling;
        let check_path = match (current, spelling.as_deref()) {
            (Some(file), _) if old == path => file.path,
            (_, Some(path)) => path,
            (Some(file), _) if file.path.is_relative() => {
                sibling = relative_to_cwd(&original)?;
                &sibling
            }
            _ => &original,
        };
        let (mut result, scopes) = scopes::with_scopes(false, || {
            check_source_with_options(&source, check_path, options)
        });
        // As with historical Python syntax errors, malformed notebooks
        // contribute no findings and can be fixed or deleted.
        for entry in fingerprints(path, &mut result, &scopes) {
            *counts.entry(entry).or_default() += 1;
        }
        Ok(())
    }

    // Sibling docstrings can introduce a source-derived name in untouched code.
    // Seed a separate reference cache using the old corpus, even for narrow checks.
    fn seed_references(&self, targets: &Targets<'_>, options: &CheckOptions) -> Result<()> {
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
            if !std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file()) {
                let matches = |paths: &[PathBuf]| {
                    paths.iter().any(|dir| {
                        let Ok(dir) = absolute(&config.project_root().join(dir)) else {
                            return false;
                        };
                        path == dir
                            || (matches!(
                                path.extension().and_then(|s| s.to_str()),
                                Some("py" | "pyi")
                            ) && targets.discoverable(&path, &dir, config))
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
                sources.insert(path, self.show(&targets.root, old)?.unwrap_or_default());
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
