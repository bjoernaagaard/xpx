//! Read a commit without checking it out. Git supplies rename pairs and the
//! tracked inventory, while normal xpx discovery supplies working-tree targets.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use anyhow::{Context, Result, ensure};
use rustc_hash::FxHashMap;

use super::{Checked, Counts, Entry, Targets, absolute, fingerprints, relative, scopes};
use crate::CheckOptions;
use crate::config::{Config, ReferencesConfig};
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
pub(crate) fn relative_to_cwd(path: &Path) -> Result<PathBuf> {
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

// Retain the config index for citation checks as well as both path forms.
struct Selection {
    index: usize,
    resolved: PathBuf,
    spelling: PathBuf,
}

#[derive(Default)]
struct LinkLookup {
    hops: u8,
    retargeted: bool,
    leaf_link: bool,
    committed_only: bool,
}

#[derive(Default)]
struct InputChanges {
    previous: Vec<PathBuf>,
    added: Vec<PathBuf>,
}

pub(crate) struct Revision {
    #[cfg(feature = "typed")]
    pub(crate) db: crate::types::engine::SharedDb,
    #[cfg(feature = "typed")]
    pub(crate) solver_imports: crate::types::engine::SolverImports,
    #[cfg(feature = "typed")]
    snapshot: OnceLock<Result<std::sync::Arc<Snapshot>, String>>,
    #[cfg(feature = "typed")]
    pub(crate) targets: Vec<PathBuf>,
    #[cfg(feature = "typed")]
    submodules: BTreeSet<String>,
    commit: String,
    tracked: BTreeSet<String>,
    links: BTreeMap<PathBuf, OnceLock<PathBuf>>,
    name_roots: Vec<Selection>,
    citations: Vec<Selection>,
    added: BTreeSet<PathBuf>,
    untracked: OnceLock<BTreeSet<PathBuf>>,
    changed: BTreeSet<String>,
    converted: BTreeSet<String>,
    renamed: BTreeMap<String, String>,
    moved: BTreeSet<String>,
}

impl Revision {
    fn resolve_commit(root: &Path, reference: &str) -> Result<String> {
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
        Ok(commit)
    }

    pub(super) fn load(root: &Path, reference: &str) -> Result<Self> {
        let commit = Self::resolve_commit(root, reference)?;
        let tree = git(root, &["ls-tree", "-rz", &commit, "--"])?;
        // Decode paths individually. Unrelated non-UTF-8 names must not
        // invalidate the inventory or desynchronize rename fields.
        let mut tracked = BTreeSet::new();
        #[cfg(feature = "typed")]
        let mut submodules = BTreeSet::new();
        let mut links = BTreeMap::new();
        for entry in tree.split(|&b| b == 0) {
            let Some((mode, path)) = std::str::from_utf8(entry)
                .ok()
                .and_then(|s| s.split_once('\t'))
            else {
                continue;
            };
            #[cfg(feature = "typed")]
            if mode.starts_with("160000") {
                submodules.insert(path.to_owned());
            }
            if mode.starts_with("100") {
                tracked.insert(path.to_owned());
            } else if mode.starts_with("120000") {
                links.insert(root.join(path), OnceLock::new());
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
        let mut added = BTreeSet::new();
        let mut deleted = false;
        while let Some(status) = fields.next() {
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
                } else if status[0] == b'A' {
                    added.insert(PathBuf::from(from));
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
            #[cfg(feature = "typed")]
            db: OnceLock::new(),
            #[cfg(feature = "typed")]
            solver_imports: crate::types::engine::SolverImports::default(),
            #[cfg(feature = "typed")]
            snapshot: OnceLock::new(),
            #[cfg(feature = "typed")]
            targets: Vec::new(),
            #[cfg(feature = "typed")]
            submodules,
            commit,
            tracked,
            links,
            name_roots: Vec::new(),
            citations: Vec::new(),
            added,
            untracked: OnceLock::new(),
            changed,
            converted,
            renamed,
            moved,
        };
        if !revision.added.is_empty() && deleted {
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
        let bytes = read_blob(root, &self.commit, &self.converted, path)?;
        // Invalid historical input has no comparable diagnostics. A Git
        // failure above is still fatal, as are errors in the current file.
        Ok(String::from_utf8(bytes).ok())
    }

    pub(super) fn was_deleted(&self, root: &Path, path: &Path) -> bool {
        use std::io::ErrorKind::{NotADirectory, NotFound};

        let Ok(cwd) = std::env::current_dir() else {
            return false;
        };
        // Keep ".." until each link is resolved. A dangling ancestor or
        // access error is different from a directory replaced by a file.
        let current: PathBuf = cwd.join(path).components().collect();
        for entry in current.ancestors() {
            match entry.symlink_metadata() {
                Err(e)
                    if matches!(e.kind(), NotFound | NotADirectory) && !entry.ends_with("..") => {}
                Ok(_) if entry != current && entry.exists() => break,
                _ => return false,
            }
        }
        let mut lookup = LinkLookup::default();
        let Ok(previous) = self.resolve_reference(root, &current, &mut lookup) else {
            return false;
        };
        // Even a dangling link can itself have been deleted. Its missing
        // children still need proof that they existed at this revision.
        if lookup.leaf_link {
            return true;
        }
        let Some((old, _)) = previous else {
            return false;
        };
        relative(root, &old).is_ok_and(|key| {
            if lookup.retargeted {
                self.tracks(&key) || self.has_links_under(&old)
            } else {
                self.changed.iter().any(|name| {
                    Path::new(name).starts_with(&key)
                        && (self.tracked.contains(name)
                            || self.links.contains_key(&root.join(name)))
                })
            }
        })
    }

    // Deduplication keeps the first input spelling, with notebook aliases
    // taking precedence. A retargeted link can change that choice even
    // when the underlying Python files are byte-for-byte unchanged.
    fn restore_inputs(&self, targets: &mut Targets<'_>) -> Result<InputChanges> {
        let cwd = std::env::current_dir()?;
        let mut changes = InputChanges::default();
        for (physical, input) in &mut targets.paths {
            let path = cwd.join(input);
            let mut lookup = LinkLookup::default();
            let old = self
                .resolve_reference(&targets.root, &path, &mut lookup)?
                .map_or(path, |(old, _)| old);
            if old == *physical {
                continue;
            }
            // An added link can expose a file already checked by a repository
            // walk. A retargeted or repaired link has its own prior scope.
            let current = std::mem::replace(physical, old);
            if !lookup.retargeted
                && !lookup.leaf_link
                && let Ok(key) = relative(&targets.root, physical)
                && !self.tracks(&key)
            {
                changes.added.push(current);
            } else {
                changes.previous.push(physical.clone());
            }
        }
        Ok(changes)
    }

    #[cfg(feature = "typed")]
    pub(crate) fn snapshot(&self, root: &Path) -> Result<std::sync::Arc<Snapshot>> {
        self.snapshot
            .get_or_init(|| {
                Snapshot::new(self, root)
                    .map(std::sync::Arc::new)
                    .map_err(|error| error.to_string())
            })
            .as_ref()
            .map(std::sync::Arc::clone)
            .map_err(|error| anyhow::anyhow!("{error}"))
    }

    #[cfg(feature = "typed")]
    fn historical_targets(
        &self,
        targets: &Targets<'_>,
        checked: &[Checked<'_>],
        changes: &InputChanges,
        config: &Config,
    ) -> Vec<PathBuf> {
        let current = checked.iter().map(|file| {
            targets
                .root
                .join(self.renamed.get(&file.relative).unwrap_or(&file.relative))
        });
        // Deleted scripts, moves out of scope, and former directory-link targets have
        // no current counterpart. Register them before any worker imports them.
        let previous = self
            .historical_candidates(changes)
            .iter()
            .filter(|old| self.tracked.contains(*old))
            .map(|old| targets.root.join(old))
            .filter(|path| targets.historical_path(path, config).is_some());
        current
            .chain(previous)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    fn historical_candidates(&self, changes: &InputChanges) -> &BTreeSet<String> {
        if changes.previous.is_empty() {
            &self.changed
        } else {
            &self.tracked
        }
    }

    pub(super) fn counts(
        mut self,
        targets: &mut Targets<'_>,
        options: &CheckOptions,
        checked: &[Checked<'_>],
    ) -> Result<(Counts, usize)> {
        let changes = self.restore_inputs(targets)?;
        #[cfg(feature = "typed")]
        if options.needs_types() {
            self.targets = self.historical_targets(targets, checked, &changes, &options.config);
        }
        let mut prior = options.clone();
        let cross_file = options.config.has_source_reference_config()
            && options
                .rule_set
                .is_enabled(&crate::rules::python::source_derived_name::RULE);
        if cross_file {
            prior.config = options.config.with_fresh_references();
            self.seed_references(targets, &prior)?;
        }
        let config = &options.config;
        self.citations =
            self.selections(&targets.root, config, &config.references().citation_paths)?;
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
            if !file.valid() {
                continue;
            }
            let previous;
            let input = if old != path || !changes.previous.is_empty() || !changes.added.is_empty()
            {
                let original = targets.root.join(old);
                let current = targets.root.join(path);
                // Only ordinary renames and newly added aliases can reach
                // outside the old selection for a predecessor.
                let spelling = if changes.added.iter().any(|root| current.starts_with(root))
                    || (old != path
                        && targets
                            .paths
                            .iter()
                            .any(|(root, _)| current.starts_with(root)))
                {
                    targets.predecessor(&original, &current, config)
                } else {
                    targets.historical_path(&original, config)
                };
                let Some(spelling) = spelling else {
                    continue;
                };
                previous = if file.path.is_relative() && spelling == original {
                    relative_to_cwd(&original)?
                } else {
                    spelling
                };
                previous.as_path()
            } else {
                file.path
            };
            // Reuse only file-local results. A clean typed target still depends
            // on its imported modules, including those outside the selected paths.
            if !file.result.depends_on_imports()
                && old == path
                && input == file.path
                && !self.changed.contains(path)
                && !self.context_changed(targets, file, config, cross_file)?
            {
                for entry in &file.entries {
                    *counts.entry(entry.clone()).or_default() += 1;
                }
            } else {
                for entry in self.file_entries(targets, old, (path, input), &prior)? {
                    *counts.entry(entry).or_default() += 1;
                }
            }
        }
        // A link can move away from a whole directory without changing
        // any of the old files. Count those files once even if still on disk.
        let candidates = self.historical_candidates(&changes);
        let mut resolved = 0;
        for old in candidates {
            if consumed.contains(old) || !self.tracked.contains(old) {
                continue;
            }
            let original = targets.root.join(old);
            if !changes
                .previous
                .iter()
                .any(|root| original.starts_with(root))
                && !self.moved.contains(old)
                && (!self.changed.contains(old) || super::still_present(&original))
            {
                continue;
            }
            if let Some(input) = targets.historical_path(&original, config) {
                // A move out of scope resolves the original findings even
                // if an unrelated new file now occupies the same path.
                resolved += self
                    .file_entries(targets, old, (old, &input), &prior)?
                    .len();
            }
        }
        Ok((counts, resolved))
    }

    fn file_entries(
        &self,
        targets: &Targets<'_>,
        old: &str,
        (path, check_path): (&str, &Path),
        options: &CheckOptions,
    ) -> Result<Vec<Entry>> {
        let root = &targets.root;
        // An unchanged name target may need re-evaluation under the old
        // reference corpus. Its bytes are already available locally.
        let source =
            if options.needs_types() || self.changed.contains(old) || !root.join(old).is_file() {
                let Some(text) = self.show(root, old)? else {
                    return Ok(Vec::new());
                };
                text
            } else {
                std::fs::read_to_string(root.join(old))
                    .with_context(|| format!("cannot read {old:?}"))?
            };
        // Path-sensitive rules must see the same spelling on both sides.
        let original = root.join(old);
        let mode = scopes::Mode::Historical(scopes::Historical {
            check_names: self
                .selected(root, &original, check_path, &self.name_roots)?
                .is_some(),
            citation: self.selected(root, &original, check_path, &self.citations)?,
        });
        let notebook = self.was_notebook(root, &original, check_path)?;
        let session = crate::Session {
            config: &options.config,
            #[cfg(feature = "typed")]
            engine: crate::types::engine::Engine::historical(options, self, root, old),
        };
        let (mut result, scopes) = scopes::with_scopes(mode, || {
            if notebook {
                return crate::notebook::check_notebook_with_options(
                    &source, check_path, options, &session,
                );
            }
            let rules = options
                .config
                .rule_set_for_path(&options.rule_set, check_path);
            let mut result = crate::check_python_source(&source, check_path, &rules, &session);
            result.source = Some(source);
            crate::filter_min_severity(result, options.min_severity)
        });
        if result.used_types
            && let Some(error) = result.io_error.as_ref()
        {
            anyhow::bail!("cannot check {old:?} at {}: {}", self.commit, error.message);
        }
        // As with historical Python syntax errors, malformed notebooks
        // contribute no findings and can be fixed or deleted.
        Ok(fingerprints(path, &mut result, &scopes))
    }

    fn context_changed(
        &self,
        targets: &Targets<'_>,
        file: &Checked<'_>,
        config: &Config,
        names: bool,
    ) -> Result<bool> {
        if !names && config.references().citation_paths.is_empty() && file.result.notebook.is_none()
        {
            return Ok(false);
        }
        let root = &targets.root;
        let original = root.join(&file.relative);
        if !config.references().citation_paths.is_empty()
            && config.matches_citation_path(file.path)
                != self
                    .selected(root, &original, file.path, &self.citations)?
                    .is_some()
        {
            return Ok(true);
        }
        if file.result.notebook.is_some() && !self.was_notebook(root, &original, file.path)? {
            return Ok(true);
        }
        if !names {
            return Ok(false);
        }
        let now = config.matches_name_path(file.path);
        Ok((now && config.has_docstring_reference_paths())
            || now
                != self
                    .selected(root, &original, file.path, &self.name_roots)?
                    .is_some())
    }

    fn was_notebook(&self, root: &Path, original: &Path, path: &Path) -> Result<bool> {
        let notebook = |p: &Path| {
            p.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("ipynb"))
        };
        Ok(notebook(original) || (notebook(path) && self.alias(root, original, path)?.is_some()))
    }

    fn selections(
        &self,
        root: &Path,
        config: &Config,
        entries: &[PathBuf],
    ) -> Result<Vec<Selection>> {
        let mut roots = Vec::new();
        if !entries.is_empty() {
            let project = std::env::current_dir()?.join(config.project_root());
            for (index, entry) in entries.iter().enumerate() {
                if let Some((resolved, spelling)) =
                    self.resolve_reference(root, &project.join(entry), &mut LinkLookup::default())?
                {
                    roots.push(Selection {
                        index,
                        resolved,
                        spelling,
                    });
                }
            }
        }
        Ok(roots)
    }

    fn selected(
        &self,
        root: &Path,
        original: &Path,
        path: &Path,
        roots: &[Selection],
    ) -> Result<Option<usize>> {
        let matches = |p: &Path| {
            roots
                .iter()
                .find(|r| p.starts_with(&r.resolved) || p.starts_with(&r.spelling))
                .map(|r| r.index)
        };
        let direct = matches(original);
        if direct.is_some() || roots.is_empty() {
            return Ok(direct);
        }
        Ok(self
            .alias(root, original, path)?
            .as_deref()
            .and_then(matches))
    }

    // Only use an explicit alias if it led to the same file at the revision.
    fn alias(&self, root: &Path, original: &Path, path: &Path) -> Result<Option<PathBuf>> {
        let input = std::env::current_dir()?.join(path);
        if input == original {
            return Ok(None);
        }
        Ok(self
            .resolve_reference(root, &input, &mut LinkLookup::default())?
            .and_then(|(target, spelling)| (target == original).then_some(spelling)))
    }

    // Expand links before "..", using only the committed tree. As in the
    // reference walker, keep the spelling after the last ".." for exclusions.
    fn resolve_reference(
        &self,
        root: &Path,
        path: &Path,
        lookup: &mut LinkLookup,
    ) -> Result<Option<(PathBuf, PathBuf)>> {
        let mut resolved = PathBuf::new();
        let mut spelling = PathBuf::new();
        let mut parts = path.components();
        while let Some(part) = parts.next() {
            if part == Component::ParentDir {
                resolved.pop();
                spelling.clone_from(&resolved);
                continue;
            }
            resolved.push(part);
            spelling.push(part);
            // An external alias can lead back into the checkout. Ignored
            // links, like ignored references, have no version in Git.
            let external;
            let committed = self.links.get(&resolved);
            let link = if let Some(slot) = committed {
                // Resolve unchanged ancestors first. An added link beneath
                // one is still new, even through an external or ignored alias.
                lookup.retargeted |= self.changed.contains(&relative(root, &resolved)?);
                if let Some(target) = slot.get() {
                    target
                } else {
                    let object = format!("{}:{}", self.commit, relative(root, &resolved)?);
                    let bytes = git(root, &["show", "--no-textconv", &object, "--"])?;
                    let target = match std::str::from_utf8(&bytes) {
                        Ok(target) => target,
                        // An unrelated non-UTF-8 destination cannot name a module in the index.
                        Err(_) if lookup.committed_only => return Ok(None),
                        Err(error) => return Err(error.into()),
                    };
                    slot.get_or_init(|| PathBuf::from(target))
                }
            } else if !lookup.committed_only
                && !root.starts_with(&resolved)
                && let Ok(target) = resolved.read_link()
                && (!resolved.starts_with(root) || self.ignored_link(root, &resolved)?)
            {
                external = target;
                &external
            } else {
                continue;
            };
            if lookup.hops == 40 {
                return Ok(None);
            }
            lookup.hops += 1;
            let target = resolved.with_file_name(link);
            let result = self.resolve_reference(root, &target, lookup)?;
            lookup.leaf_link =
                parts.as_path().as_os_str().is_empty() && (committed.is_some() || lookup.leaf_link);
            let Some((dest, _)) = result else {
                return Ok(None);
            };
            // An unchanged link may have been dangling until a new
            // intermediate link was added. Its children enter scope too.
            if committed.is_some()
                && !parts.as_path().as_os_str().is_empty()
                && let Ok(key) = relative(root, &dest)
                && !self.tracks(&key)
                && !self.has_links_under(&dest)
            {
                lookup.retargeted = true;
            }
            resolved = dest;
        }
        Ok(Some((resolved, spelling)))
    }

    fn untracked(&self, root: &Path) -> Result<&BTreeSet<PathBuf>> {
        if let Some(files) = self.untracked.get() {
            return Ok(files);
        }
        let bytes = git(
            root,
            &["ls-files", "-z", "--others", "--exclude-standard", "--"],
        )?;
        Ok(self.untracked.get_or_init(|| {
            bytes
                .split(|&b| b == 0)
                .filter(|s| !s.is_empty())
                .filter_map(|s| std::str::from_utf8(s).ok())
                .map(PathBuf::from)
                .collect()
        }))
    }

    fn ignored_link(&self, root: &Path, link: &Path) -> Result<bool> {
        let key = relative(root, link)?;
        // A live link replacing a committed file or directory cannot
        // supply historical contents, even if it is now ignored.
        let others = self.untracked(root)?;
        Ok(!self.tracks(&key)
            && !self.changed.contains(&key)
            && !self.renamed.contains_key(&key)
            && !Path::new(&key)
                .ancestors()
                .any(|dir| self.added.contains(dir) || others.contains(dir)))
    }

    fn has_links_under(&self, path: &Path) -> bool {
        self.links
            .range(path.to_owned()..)
            .next()
            .is_some_and(|(link, _)| link.starts_with(path))
    }

    fn tracks(&self, key: &str) -> bool {
        key.is_empty()
            || self.tracked.contains(key)
            || self
                .tracked
                .range(format!("{key}/")..)
                .next()
                .is_some_and(|p| Path::new(p).starts_with(key))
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
            let Some((resolved, spelling)) =
                self.resolve_reference(root, &path, &mut LinkLookup::default())?
            else {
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
        let project = std::env::current_dir()?.join(config.project_root());
        let mut live = ReferencesConfig::default();
        self.name_roots = if refs.name_paths.is_empty() {
            self.selections(root, config, &[PathBuf::from(".")])?
        } else {
            self.selections(root, config, &refs.name_paths)?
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
        let others = self.untracked(root)?;
        files.retain(|p, _| {
            !p.starts_with(root)
                || relative(root, p).is_ok_and(|key| {
                    self.tracked.contains(&key)
                        || !(self.changed.contains(&key)
                            || self.renamed.contains_key(&key)
                            || Path::new(&key)
                                .ancestors()
                                .any(|dir| self.added.contains(dir) || others.contains(dir)))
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
                            let base = if spelling.starts_with(&project) {
                                spelling
                            } else {
                                dir
                            };
                            !config.is_excluded_entry(&base.join(rel), base, false)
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

fn read_blob(
    root: &Path,
    commit: &str,
    converted: &BTreeSet<String>,
    path: &str,
) -> Result<Vec<u8>> {
    let object = format!("{commit}:{path}");
    // Compare checkout content on both sides, including LFS notebooks
    // whose raw blobs are only pointers. Git applies configured filters.
    let bytes = if converted.contains(path) {
        git_with_attrs(root, &["cat-file", "--filters", &object], Some(commit))
    } else {
        git(root, &["show", "--no-textconv", &object, "--"])
    }
    .with_context(|| format!("cannot read {path:?} at {commit}"))?;
    Ok(bytes)
}

/// Ruff owns metadata, directory lookup and canonicalization in a closed filesystem.
/// Only blobs actually requested by ty are decoded, using the same Git filters as targets.
#[cfg(feature = "typed")]
#[derive(Debug)]
pub(crate) struct Snapshot {
    pub index: ruff_db::system::InMemorySystem,
    external: BTreeSet<ruff_db::system::SystemPathBuf>,
    links: BTreeMap<ruff_db::system::SystemPathBuf, ruff_db::system::SystemPathBuf>,
    root: PathBuf,
    commit: String,
    converted: BTreeSet<String>,
    pub error: OnceLock<String>,
}

#[cfg(feature = "typed")]
impl Snapshot {
    pub fn new(revision: &Revision, root: &Path) -> Result<Self> {
        use ruff_db::system::{InMemorySystem, SystemPath};
        let index = InMemorySystem::default();
        let base = SystemPath::from_std_path(root)
            .context("non-UTF-8 Git root")?
            .simplified();
        // Git does not track its own marker, but ty needs it to locate src/ for
        // scripts outside an explicitly configured subproject.
        index.fs().create_directory_all(base.join(".git"))?;
        for name in &revision.tracked {
            index.fs().write_file_all(base.join(name), "")?;
        }
        let external = Self::index_external(revision, root, base, &index)?;
        // MemoryFileSystem has no symlink nodes. Index each valid link for directory
        // listings, and route its contents through the same committed-link resolver.
        let mut links = BTreeMap::new();
        let mut directories = Vec::new();
        for path in revision.links.keys() {
            let mut lookup = LinkLookup {
                committed_only: true,
                ..LinkLookup::default()
            };
            let Some((destination, _)) = revision.resolve_reference(root, path, &mut lookup)?
            else {
                continue;
            };
            let link = SystemPath::from_std_path(path)
                .context("non-UTF-8 Git link")?
                .simplified();
            let Some(dest) = SystemPath::from_std_path(&destination).map(SystemPath::simplified)
            else {
                continue;
            };
            // Only the roots of ignored trees and submodules appear in the index.
            let outside = !dest.starts_with(base) || dest.ancestors().any(|p| external.contains(p));
            if index.fs().is_file(dest) || (outside && dest.as_std_path().is_file()) {
                index.fs().write_file_all(link, "")?;
            } else if outside && dest.as_std_path().is_dir() {
                index.fs().create_directory_all(link)?;
            } else {
                directories.push((link.to_path_buf(), dest.to_path_buf()));
                continue;
            }
            links.insert(link.to_path_buf(), dest.to_path_buf());
        }
        // File aliases may be the only entries creating a directory in the index.
        while !directories.is_empty() {
            let count = directories.len();
            let mut pending = Vec::new();
            for (link, dest) in directories {
                if index.fs().is_directory(&dest) {
                    index.fs().create_directory_all(&link)?;
                    links.insert(link, dest);
                } else {
                    pending.push((link, dest));
                }
            }
            if pending.len() == count {
                break;
            }
            directories = pending;
        }
        Ok(Self {
            index,
            external,
            links,
            root: base.as_std_path().to_owned(),
            commit: revision.commit.clone(),
            converted: revision.converted.clone(),
            error: OnceLock::new(),
        })
    }

    // Make external entries visible in the parent's historical directory listing.
    // Ask Git only for ignored names, collapsing ignored trees such as .venv/.
    fn index_external(
        revision: &Revision,
        raw_root: &Path,
        root: &ruff_db::system::SystemPath,
        index: &ruff_db::system::InMemorySystem,
    ) -> Result<BTreeSet<ruff_db::system::SystemPathBuf>> {
        let ignored = git(
            raw_root,
            &[
                "ls-files",
                "-z",
                "--others",
                "--ignored",
                "--exclude-standard",
                "--directory",
                "--",
            ],
        )?;
        let names = ignored
            .split(|&byte| byte == 0)
            .filter_map(|name| std::str::from_utf8(name).ok())
            .map(|name| name.trim_end_matches('/'))
            .filter(|name| !name.is_empty());
        let mut external = BTreeSet::new();
        for name in names.chain(revision.submodules.iter().map(String::as_str)) {
            let path = root.join(name);
            // Git link keys retain the canonical Windows verbatim prefix.
            let raw_path = raw_root.join(name);
            // Do not overlay a historical file or link with a newly ignored tree.
            if revision.changed.contains(name)
                || revision.renamed.contains_key(name)
                || revision.tracks(name)
                || revision.has_links_under(&raw_path)
                || raw_path
                    .ancestors()
                    .any(|entry| revision.links.contains_key(entry))
                || path
                    .ancestors()
                    .any(|entry| index.fs().is_file(entry) || external.contains(entry))
            {
                continue;
            }
            if path.as_std_path().is_dir() {
                index.fs().create_directory_all(&path)?;
            } else if path.as_std_path().is_file() {
                index.fs().write_file_all(&path, "")?;
            } else {
                continue;
            }
            external.insert(path);
        }
        Ok(external)
    }

    pub fn contains(&self, path: &ruff_db::system::SystemPath) -> bool {
        path.as_std_path().starts_with(&self.root)
            && !path.ancestors().any(|p| self.external.contains(p))
    }

    pub fn resolve<'a>(
        &self,
        mut resolved: std::borrow::Cow<'a, ruff_db::system::SystemPath>,
    ) -> std::borrow::Cow<'a, ruff_db::system::SystemPath> {
        use std::borrow::Cow;
        if self.links.is_empty() {
            return resolved;
        }
        // A directory alias may contain another link. Bound recursive directory aliases.
        for _ in 0..40 {
            let Some(next) = resolved.ancestors().find_map(|parent| {
                let target = self.links.get(parent)?;
                Some(if parent == resolved.as_ref() {
                    target.to_path_buf()
                } else {
                    target.join(resolved.strip_prefix(parent).ok()?)
                })
            }) else {
                break;
            };
            resolved = Cow::Owned(next);
        }
        resolved
    }

    pub fn read(&self, path: &ruff_db::system::SystemPath) -> std::io::Result<String> {
        let path = self.index.fs().canonicalize(path)?;
        // A cycle through an external alias can exhaust the resolver's hop limit.
        if self.links.contains_key(&path) {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        let key = relative(&self.root, path.as_std_path()).map_err(std::io::Error::other)?;
        let bytes =
            read_blob(&self.root, &self.commit, &self.converted, &key).map_err(|error| {
                self.error.get_or_init(|| error.to_string());
                std::io::Error::other(error)
            })?;
        String::from_utf8(bytes).map_err(std::io::Error::other)
    }
}
