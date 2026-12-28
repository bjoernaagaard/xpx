//! Read a commit without checking it out. Git supplies rename pairs and the
//! tracked inventory, while normal xpx discovery supplies working-tree targets.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, ensure};
use rustc_hash::FxHashMap;

use super::{Checked, Counts, Targets, absolute, fingerprints, relative, scopes};
use crate::CheckOptions;
use crate::config::ReferencesConfig;
use crate::references::ReferenceExtractFlags;

fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    git_with_attrs(dir, args, None)
}

fn git_with_attrs(dir: &Path, args: &[&str], revision: Option<&str>) -> Result<Vec<u8>> {
    let mut command = Command::new("git");
    command.env_remove("GIT_ATTR_SOURCE");
    if let Some(commit) = revision {
        command.env("GIT_ATTR_SOURCE", commit);
    }
    let output = command
        // Hook environments may point at a different worktree or index.
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        // The conversion query uses an internal attribute pathspec.
        .env_remove("GIT_LITERAL_PATHSPECS")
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

fn converted_paths(root: &Path, revision: Option<&str>) -> Result<BTreeSet<String>> {
    let overlay = revision.map(|id| format!("--with-tree={id}"));
    let mut args = vec!["ls-files", "-z"];
    args.extend(overlay.as_deref());
    args.extend([
        "--",
        ":(exclude,attr:!filter !working-tree-encoding !ident)",
    ]);
    let names = git_with_attrs(root, &args, revision)?;
    Ok(names
        .split(|&b| b == 0)
        .filter(|name| !name.is_empty())
        .filter_map(|name| std::str::from_utf8(name).ok())
        .map(str::to_owned)
        .collect())
}

pub(super) struct Revision {
    commit: String,
    tracked: BTreeSet<String>,
    links: BTreeSet<PathBuf>,
    name_roots: Vec<PathBuf>,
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
        let mut tracked = BTreeSet::new();
        let mut links = BTreeSet::new();
        for entry in tree.split(|&b| b == 0) {
            let Some((mode, path)) = std::str::from_utf8(entry)
                .ok()
                .and_then(|s| s.split_once('\t'))
            else {
                continue;
            };
            if mode.starts_with("100") {
                tracked.insert(path.to_owned());
            } else if mode.starts_with("120000") {
                links.insert(root.join(path));
            }
        }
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
        // A clean diff can hide a working-tree edit. Either side may
        // have conversions, but only the old attributes decode old blobs.
        let converted = converted_paths(root, Some(&commit))?;
        for path in converted.iter().chain(&converted_paths(root, None)?) {
            if root.join(path).is_file() {
                changed.insert(path.clone());
            }
        }
        let mut revision = Self {
            commit,
            tracked,
            links,
            name_roots: Vec::new(),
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
            git_with_attrs(
                root,
                &["cat-file", "--filters", &object],
                Some(&self.commit),
            )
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
        mut self,
        targets: &Targets<'_>,
        options: &CheckOptions,
        checked: &[Checked<'_>],
    ) -> Result<Counts> {
        let mut prior = options.clone();
        let cross_file = options.config.has_source_reference_config()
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
                && !(cross_file && self.names_changed(targets, file, options)?)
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
        let mode = scopes::Mode::Historical {
            check_names: self.check_names(root, &original, check_path)?,
        };
        let (mut result, scopes) = scopes::with_scopes(mode, || {
            // The committed filename decides the parser. Today's path might
            // now be a symlink to a different file type.
            if original
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("ipynb"))
            {
                return crate::notebook::check_notebook_with_options(&source, check_path, options);
            }
            let rules = options
                .config
                .rule_set_for_path(&options.rule_set, check_path);
            let mut result =
                crate::check_python_source(&source, check_path, &rules, &options.config);
            result.source = Some(source);
            crate::filter_min_severity(result, options.min_severity)
        });
        // As with historical Python syntax errors, malformed notebooks
        // contribute no findings and can be fixed or deleted.
        for entry in fingerprints(path, &mut result, &scopes) {
            *counts.entry(entry).or_default() += 1;
        }
        Ok(())
    }

    fn names_changed(
        &self,
        targets: &Targets<'_>,
        file: &Checked<'_>,
        options: &CheckOptions,
    ) -> Result<bool> {
        let now = options.config.matches_name_path(file.path);
        if now && options.config.has_docstring_reference_paths() {
            return Ok(true);
        }
        let root = &targets.root;
        Ok(now != self.check_names(root, &root.join(&file.relative), file.path)?)
    }

    fn check_names(&self, root: &Path, original: &Path, path: &Path) -> Result<bool> {
        let matches = |p: &Path| self.name_roots.iter().any(|dir| p.starts_with(dir));
        if matches(original) {
            return Ok(true);
        }
        if self.name_roots.is_empty() || self.links.is_empty() {
            return Ok(false);
        }
        // Explicit symlink inputs also match their lexical name, provided
        // that spelling led to the same file at the compared revision.
        let input = std::env::current_dir()?.join(path);
        Ok(input != original
            && self
                .resolve_reference(root, &input, &mut 40)?
                .is_some_and(|(target, spelling)| target == original && matches(&spelling)))
    }

    // Expand links before "..", using only the committed tree. As in the
    // reference walker, keep the spelling after the last ".." for exclusions.
    fn resolve_reference(
        &self,
        root: &Path,
        path: &Path,
        remaining: &mut u8,
    ) -> Result<Option<(PathBuf, PathBuf)>> {
        let mut resolved = PathBuf::new();
        let mut spelling = PathBuf::new();
        for part in path.components() {
            if part == Component::ParentDir {
                resolved.pop();
                spelling.clone_from(&resolved);
                continue;
            }
            resolved.push(part);
            spelling.push(part);
            // An external alias can lead back into the checkout. Once
            // inside, only committed links may redirect this path.
            let link = if self.links.contains(&resolved) {
                let object = format!("{}:{}", self.commit, relative(root, &resolved)?);
                let bytes = git(root, &["show", "--no-textconv", &object, "--"])?;
                PathBuf::from(std::str::from_utf8(&bytes)?)
            } else if !resolved.starts_with(root)
                && !root.starts_with(&resolved)
                && let Ok(target) = resolved.read_link()
            {
                target
            } else {
                continue;
            };
            if *remaining == 0 {
                return Ok(None);
            }
            *remaining -= 1;
            let target = resolved.with_file_name(link);
            let Some((dest, _)) = self.resolve_reference(root, &target, remaining)? else {
                return Ok(None);
            };
            resolved = dest;
        }
        Ok(Some((resolved, spelling)))
    }

    fn reference_roots(
        &self,
        root: &Path,
        project: &Path,
        entries: &[PathBuf],
        live: &mut Vec<PathBuf>,
    ) -> Result<Vec<(PathBuf, PathBuf)>> {
        let mut roots = Vec::new();
        for entry in entries {
            let path = project.join(entry);
            let Some((resolved, spelling)) = self.resolve_reference(root, &path, &mut 40)? else {
                continue;
            };
            // Only walk configured paths that still reach the same place.
            // A historical link cannot authorize a new external read.
            if absolute(&path)? == resolved {
                live.push(entry.to_owned());
            }
            if resolved.starts_with(root) || root.starts_with(&resolved) {
                roots.push((resolved, spelling));
            }
        }
        Ok(roots)
    }

    // Build the historical corpus from tracked names, not from canonical
    // targets of working-tree symlinks. Only changed inputs need a Git read.
    fn seed_references(&mut self, targets: &Targets<'_>, options: &CheckOptions) -> Result<()> {
        let config = &options.config;
        let refs = config.references();
        let root = &targets.root;
        let project = absolute(config.project_root())?;
        let mut live = ReferencesConfig::default();
        self.name_roots = if refs.name_paths.is_empty() {
            vec![project.clone()]
        } else {
            self.reference_roots(root, &project, &refs.name_paths, &mut live.name_paths)?
                .into_iter()
                .flat_map(|(dir, spelling)| [dir, spelling])
                .collect()
        };
        if !config.has_docstring_reference_paths() {
            return Ok(());
        }
        let titles = self.reference_roots(
            root,
            &project,
            &refs.title_acronym_paths,
            &mut live.title_acronym_paths,
        )?;
        let surnames = self.reference_roots(
            root,
            &project,
            &refs.surname_reference_paths,
            &mut live.surname_reference_paths,
        )?;
        let mut files = crate::references::reference_python_files_map(&project, &live, config);
        // Keep configured ignored files and submodule references like other
        // external inputs. Ordinary untracked files belong only to today.
        let others = git(
            root,
            &["ls-files", "-z", "--others", "--exclude-standard", "--"],
        )?;
        let others: BTreeSet<_> = others.split(|&b| b == 0).collect();
        files.retain(|p, _| {
            !p.starts_with(root)
                || relative(root, p).is_ok_and(|key| {
                    self.tracked.contains(&key)
                        || !(self.changed.contains(&key)
                            || self.renamed.contains_key(&key)
                            || others.contains(key.as_bytes()))
                })
        });
        let mut sources = FxHashMap::default();
        for old in &self.tracked {
            let path = root.join(old);
            let matches = |paths: &[(PathBuf, PathBuf)]| {
                paths.iter().any(|(dir, spelling)| {
                    path == *dir
                        || (matches!(
                            path.extension().and_then(|s| s.to_str()),
                            Some("py" | "pyi")
                        ) && path.strip_prefix(dir).is_ok_and(|rel| {
                            !config.is_excluded_entry(&spelling.join(rel), spelling, false)
                                && !targets.ignored(&path, dir)
                        }))
                })
            };
            let present = files.get(&path).copied().unwrap_or_default();
            let flags = ReferenceExtractFlags {
                acronyms: present.acronyms || matches(&titles),
                surnames: present.surnames || matches(&surnames),
            };
            if flags.acronyms || flags.surnames {
                if self.changed.contains(old) {
                    sources.insert(path.clone(), self.show(root, old)?.unwrap_or_default());
                }
                files.insert(path, flags);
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
