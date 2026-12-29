//! Pick the parser before building an AST. Ruff's indexed module cannot be built
//! from a standalone Parsed, so use its streaming lexer for the import gate.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result, anyhow};
use ruff_db::system::{OsSystem, System, SystemPath, SystemPathBuf};
use ruff_notebook::Notebook;
use ruff_python_ast::token::TokenKind;
use ruff_python_parser::{Mode, lexer::lex};
use unicode_normalization::UnicodeNormalization;

use super::db::roots_for_system;
use super::overlay::Buffer;
use super::{
    EnvironmentMode, OverlaySystem, TargetLoadError, TyConfig, XpxDb, build_ty_rayon_pool,
    virtual_stub_root,
};
use crate::baseline::git::{Revision, Snapshot};
use crate::checker::ModuleInput;
use crate::config::{Config, TypeCheckMode};
use crate::registry::{Pack, PackSet, RuleSet};
use crate::{CheckOptions, FileCheckResult, io_failure};

#[cfg(test)]
thread_local! {
    pub(super) static DBS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn install<T: Send>(jobs: usize, check: impl FnOnce() -> T + Send) -> Result<T> {
    // Reuse the default pool across library / golden calls. Rayon reads RAYON_NUM_THREADS.
    static DEFAULT: OnceLock<Result<rayon::ThreadPool, String>> = OnceLock::new();
    if jobs != 0 {
        return Ok(build_ty_rayon_pool(jobs)?.install(check));
    }
    let pool = DEFAULT.get_or_init(|| build_ty_rayon_pool(0).map_err(|e| e.to_string()));
    Ok(pool.as_ref().map_err(|e| anyhow!("{e}"))?.install(check))
}

/// Check a golden buffer with vendored typeshed and conditional stubs only.
/// The virtual path still drives pack settings and diagnostic locations.
pub fn check_source_hermetic(
    source: &str,
    path: &Path,
    rules: &RuleSet,
    config: &Config,
) -> FileCheckResult {
    let rules = config.rule_set_for_path(rules, path);
    if rules.type_packs().is_empty() {
        return crate::check_buffer(source, path, &rules, &crate::Session::source(config));
    }
    install(0, || {
        let mut session = crate::Session::source(config);
        session.engine.hermetic = true;
        crate::check_buffer(source, path, &rules, &session)
    })
    .unwrap_or_else(|err| io_failure(path, err.to_string()))
}

pub(crate) type SharedDb = OnceLock<Result<Mutex<XpxDb>, String>>;

#[derive(Clone, Copy)]
struct History<'a> {
    revision: &'a Revision,
    root: &'a Path,
    old: &'a str,
}

pub(crate) struct Engine<'a> {
    options: Option<&'a CheckOptions>,
    files: &'a [PathBuf],
    history: Option<History<'a>>,
    shared: SharedDb,
    hermetic: bool,
    buffered: bool,
    pub(crate) repository: Option<&'a Path>,
}

impl<'a> Engine<'a> {
    pub fn new(options: Option<&'a CheckOptions>, files: &'a [PathBuf]) -> Self {
        Self {
            options,
            files,
            history: None,
            shared: OnceLock::new(),
            hermetic: false,
            buffered: files.is_empty(),
            repository: None,
        }
    }

    pub fn historical(
        options: &'a CheckOptions,
        revision: &'a Revision,
        root: &'a Path,
        old: &'a str,
    ) -> Self {
        Self {
            history: Some(History {
                revision,
                root,
                old,
            }),
            repository: Some(root),
            buffered: false,
            ..Self::new(Some(options), &revision.targets)
        }
    }

    pub fn for_edits(&self) -> Self {
        Self {
            buffered: true,
            repository: self.repository,
            history: self.history,
            hermetic: self.hermetic,
            ..Self::new(self.options, self.files)
        }
    }

    pub fn update(
        &mut self,
        text: &str,
        map: &ruff_diagnostics::SourceMap,
    ) -> Result<(), crate::FileIoError> {
        if let Some(Ok(db)) = self.shared.get_mut() {
            db.get_mut()
                .expect("private edit database has no concurrent users")
                .update_buffer(text, map)?;
        }
        Ok(())
    }

    fn project_root<'b>(&'b self, config: &'b Config) -> &'b Path {
        let root = config.project_root();
        self.repository
            .filter(|repo| !root.starts_with(repo))
            .unwrap_or(root)
    }

    pub fn active(&self, source: &str, notebook: Option<&Notebook>, rules: &RuleSet) -> bool {
        let packs = rules.type_packs();
        if packs.is_empty()
            || self
                .options
                .is_some_and(|o| o.type_check == TypeCheckMode::Off)
        {
            return false;
        }
        if Pack::ALL
            .iter()
            .any(|&p| packs.contains(p) && p.meta().every_file)
        {
            return true;
        }
        match notebook {
            Some(nb) => nb
                .cell_offsets()
                .content_ranges()
                .any(|range| imports(&source[range], Mode::Ipython, packs)),
            None => imports(source, Mode::Module, packs),
        }
    }

    fn in_project(&self, path: &Path, config: &Config) -> bool {
        let root = self.project_root(config);
        if self.history.is_some() {
            return path.starts_with(root);
        }
        std::env::current_dir().is_ok_and(|cwd| {
            path.canonicalize()
                .is_ok_and(|p| p.starts_with(cwd.join(root)))
        })
    }

    fn database(&self, buffer: Option<Buffer>, path: &Path, config: &Config) -> Result<XpxDb> {
        let cwd = SystemPathBuf::from_path_buf(std::env::current_dir()?)
            .map_err(|_| anyhow!("non-UTF-8 current directory"))?;
        let mut system = OverlaySystem::new(
            OsSystem::new(&cwd),
            virtual_stub_root().to_path_buf(),
            &BTreeSet::new(),
            false,
        );
        let root = self.project_root(config);
        if let Some(history) = &self.history {
            system.snapshot = Some(Arc::new(Snapshot::new(history.revision, history.root)?));
        }
        let raw = SystemPath::from_std_path(path).context("non-UTF-8 input path")?;
        let target = if self.hermetic {
            let name = SystemPath::absolute(raw, &cwd);
            system.isolate(&name)?;
            name
        } else if self.history.is_some() {
            system.canonicalize_path(raw)?
        } else {
            buffer_path(system.os(), &cwd.join(raw))
        };
        let project = SystemPath::from_std_path(root).context("non-UTF-8 project root")?;
        let in_project = target.starts_with(SystemPath::absolute(project, &cwd));
        if let Some(input) = buffer {
            system.buffer = Some(Arc::new((target.clone(), input)));
        }
        let target = [target.into_std_path_buf()];
        let python = self
            .options
            .and_then(|o| o.python.as_deref())
            .or_else(|| config.python());
        let environment = if self.hermetic {
            EnvironmentMode::OfflineHermetic
        } else if let Some(python) = python {
            EnvironmentMode::Explicit(python.to_owned())
        } else {
            EnvironmentMode::AutoDiscover
        };
        let roots = roots_for_system(&system, in_project.then_some(root), &target);
        let settings = TyConfig {
            environment,
            project_root: Some(root.to_owned()),
            src_roots: roots
                .into_iter()
                .map(SystemPathBuf::into_std_path_buf)
                .collect(),
            python_version: self
                .options
                .and_then(|o| o.python_version)
                .or_else(|| config.python_version()),
            ..TyConfig::default()
        };
        let db = XpxDb::with_system(&settings, system)?;
        if !self.buffered && in_project {
            db.register_explicit_targets(self.files);
        } else {
            db.register_explicit_targets(&target);
        }
        Ok(db)
    }

    pub fn check(
        &self,
        source: &str,
        notebook: Option<&Notebook>,
        path: &Path,
        config: &Config,
        check: impl FnOnce(ModuleInput<'_>) -> FileCheckResult,
    ) -> FileCheckResult {
        let historical;
        let (shared, target) = if let Some(history) = &self.history {
            historical = history.root.join(history.old);
            (&history.revision.db, historical.as_path())
        } else {
            (&self.shared, path)
        };
        // An .ipynb alias can point at a file without a notebook extension.
        // Preserve the validated cells without changing how other targets import it.
        let alias = notebook.is_some()
            && if self.history.is_some() {
                !crate::notebook::has_notebook_extension(target)
            } else {
                target.is_symlink()
            };
        // Outside the project a standalone script needs a private search path.
        let local = SharedDb::new();
        let scoped = if self.buffered {
            &self.shared
        } else if alias || !self.in_project(target, config) {
            &local
        } else {
            shared
        };
        let db = scoped.get_or_init(|| {
            let buffer = (alias || self.buffered).then(|| match notebook {
                Some(nb) => Buffer::Notebook(Box::new(nb.clone())),
                None => Buffer::Python(source.to_owned()),
            });
            self.database(buffer, target, config)
                .map(Mutex::new)
                .map_err(|err| err.to_string())
        });
        let db = match db {
            Ok(db) => db
                .lock()
                .expect("only cloning the Salsa handle holds the database lock")
                .clone(),
            Err(err) => return io_failure(path, err.to_owned()),
        };
        let file = match db.open_target_file(db.buffer_path().unwrap_or(target)) {
            Ok(file) => file,
            Err(err) => return io_failure(path, err.message),
        };
        let loaded = match db.load_opened_file(file, path, true) {
            Ok(loaded) => loaded,
            Err(TargetLoadError::Io(err)) => return io_failure(path, err.message),
            Err(TargetLoadError::Syntax(err)) => {
                return FileCheckResult {
                    syntax_error: Some(err),
                    ..FileCheckResult::default()
                };
            }
        };
        if loaded.source.as_str() != source || loaded.source.is_notebook() != notebook.is_some() {
            return io_failure(path, "source changed during typed analysis".into());
        }
        let parsed = loaded.parsed();
        let result = check(ModuleInput {
            module: parsed.syntax(),
            tokens: parsed.tokens(&db),
            typed: Some((&db, file, parsed)),
        });
        if let Some(error) = db.snapshot_error() {
            return io_failure(path, error.to_owned());
        }
        result
    }
}

// A virtual leaf need not exist. Resolve its longest existing ancestor before
// collapsing ".." so a symlink followed by ".." follows the filesystem.
fn buffer_path(system: &OsSystem, path: &SystemPath) -> SystemPathBuf {
    for parent in path.ancestors() {
        if let Ok(base) = system.canonicalize_path(parent)
            && let Ok(suffix) = path.strip_prefix(parent)
        {
            return SystemPath::absolute(suffix, base);
        }
    }
    SystemPath::absolute(path, system.current_directory())
}

// Inspect only root positions. A from-import's member list, aliases and relative
// imports cannot activate a library pack. The AST gate remains authoritative.
fn imports(source: &str, mode: Mode, packs: PackSet) -> bool {
    enum Position {
        Other,
        FromRoot,
        FromModule(bool),
        ImportRoot,
        ImportList,
    }
    let matches = |name: &str| {
        Pack::ALL.iter().any(|&pack| {
            packs.contains(pack)
                && pack.meta().import_roots.iter().any(|&candidate| {
                    name == candidate || (!name.is_ascii() && name.nfkc().eq(candidate.chars()))
                })
        })
    };
    let mut lexer = lex(source, mode);
    let mut position = Position::Other;
    loop {
        let kind = lexer.next_token();
        if kind.is_trivia() {
            continue;
        }
        position = match (kind, position) {
            (TokenKind::EndOfFile, _) => return false,
            (TokenKind::Newline | TokenKind::Semi, _) => Position::Other,
            // Wait for "import" so "yield from polars" and exception chaining stay cold.
            (TokenKind::From, _) => Position::FromRoot,
            (TokenKind::Import, Position::FromModule(true)) => return true,
            (TokenKind::Import, Position::FromModule(false)) => Position::Other,
            (TokenKind::Import, _) | (TokenKind::Comma, Position::ImportList) => {
                Position::ImportRoot
            }
            (_, Position::FromRoot) => {
                Position::FromModule(matches(&source[lexer.current_range()]))
            }
            (_, Position::ImportRoot) => {
                if matches(&source[lexer.current_range()]) {
                    return true;
                }
                Position::ImportList
            }
            (_, current) => current,
        };
    }
}

#[cfg(test)]
pub(crate) mod tests;
