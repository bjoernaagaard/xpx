use std::any::Any;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::Arc;

use ruff_db::file_revision::FileRevision;
use ruff_db::system::walk_directory::WalkDirectoryBuilder;
use ruff_db::system::{
    CommandExecutor, DirectoryEntry, FileType, Metadata, OsSystem, Result, System, SystemPath,
    SystemPathBuf, SystemVirtualPath, WhichResult, WritableSystem,
};
use ruff_notebook::{Notebook, NotebookError};

use crate::baseline::git::Snapshot;
use crate::types::stubs::{
    BUNDLED_STUBS, PROBES_FILE_NAME, PROBES_STUB_CONTENT, join_virtual_stub_path,
};

#[derive(Debug, Clone)]
enum VirtualNode {
    File(&'static str),
    Directory(BTreeMap<String, FileType>),
}

#[derive(Debug)]
struct VirtualStubTree {
    root: SystemPathBuf,
    nodes: BTreeMap<SystemPathBuf, VirtualNode>,
}

impl VirtualStubTree {
    fn new(
        root: SystemPathBuf,
        enabled_libraries: &BTreeSet<&'static str>,
        mount_probes: bool,
    ) -> Self {
        let mut nodes = BTreeMap::new();
        nodes.insert(root.clone(), VirtualNode::Directory(BTreeMap::new()));

        let mut tree = Self { root, nodes };
        if mount_probes {
            tree.insert_file(PROBES_FILE_NAME, PROBES_STUB_CONTENT);
        }
        for stub in BUNDLED_STUBS {
            if enabled_libraries.contains(stub.library) {
                tree.insert_file(stub.rel_path, stub.content);
            }
        }
        tree
    }

    fn insert_file(&mut self, rel_posix: &str, content: &'static str) {
        let segments: Vec<&str> = rel_posix
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        let Some((&file_name, dirs)) = segments.split_last() else {
            return;
        };

        let mut current = self.root.clone();
        for &dir_name in dirs {
            self.register_child(&current, dir_name, FileType::Directory);
            current.push(dir_name);
            self.nodes
                .entry(current.clone())
                .or_insert_with(|| VirtualNode::Directory(BTreeMap::new()));
        }

        self.register_child(&current, file_name, FileType::File);
        let full_path = join_virtual_stub_path(&self.root, rel_posix);
        self.nodes.insert(full_path, VirtualNode::File(content));
    }

    fn register_child(&mut self, parent: &SystemPath, name: &str, file_type: FileType) {
        if let Some(VirtualNode::Directory(children)) = self.nodes.get_mut(parent) {
            children.insert(name.to_string(), file_type);
        }
    }

    fn normalize(&self, path: &SystemPath) -> Option<SystemPathBuf> {
        let rel = path.strip_prefix(&self.root).ok()?;
        let mut normalized = self.root.clone();
        for comp in rel.components() {
            match comp.as_str() {
                "" | "." => {}
                ".." => {
                    if normalized == self.root {
                        return None;
                    }
                    normalized = normalized.parent()?.to_path_buf();
                }
                other => normalized.push(other),
            }
        }
        Some(normalized)
    }

    fn is_under_root(&self, path: &SystemPath) -> bool {
        path == self.root.as_path() || path.starts_with(&self.root)
    }

    fn lookup(&self, path: &SystemPath) -> Option<(SystemPathBuf, &VirtualNode)> {
        let normalized = self.normalize(path)?;
        let node = self.nodes.get(&normalized)?;
        Some((normalized, node))
    }
}

#[derive(Debug)]
pub(super) enum Buffer {
    Python(String),
    Notebook(Box<Notebook>),
}

/// Cross-platform [`System`] overlaying an immutable virtual stub directory on top of [`OsSystem`].
///
/// Implements [`System`] directly without delegating Windows paths to `MemoryFileSystem`.
#[derive(Debug, Clone)]
pub struct OverlaySystem {
    os: OsSystem,
    isolated: Option<ruff_db::system::InMemorySystem>,
    virtual_tree: Arc<VirtualStubTree>,
    pub(super) environment_roots: Arc<[SystemPathBuf]>,
    pub(super) snapshot: Option<Arc<Snapshot>>,
    pub(super) buffer: Option<Arc<(SystemPathBuf, Buffer)>>,
}

impl OverlaySystem {
    pub fn new(
        os: OsSystem,
        virtual_root: SystemPathBuf,
        enabled_libraries: &BTreeSet<&'static str>,
        mount_probes: bool,
    ) -> Self {
        let virtual_tree = Arc::new(VirtualStubTree::new(
            virtual_root,
            enabled_libraries,
            mount_probes,
        ));
        Self {
            os,
            isolated: None,
            virtual_tree,
            environment_roots: Arc::default(),
            snapshot: None,
            buffer: None,
        }
    }

    pub(super) fn mount_stubs(&mut self, libraries: &BTreeSet<&'static str>) {
        self.virtual_tree = Arc::new(VirtualStubTree::new(
            self.virtual_root().to_path_buf(),
            libraries,
            true,
        ));
    }

    pub(super) fn isolate(&mut self, path: &SystemPath) -> Result<()> {
        let memory = ruff_db::system::InMemorySystem::default();
        memory.fs().create_directory_all(self.current_directory())?;
        if let Some(parent) = path.parent() {
            memory.fs().create_directory_all(parent)?;
        }
        self.isolated = Some(memory);
        Ok(())
    }

    fn base(&self) -> &dyn System {
        if let Some(memory) = &self.isolated {
            memory
        } else {
            &self.os
        }
    }

    // Read repository files at the revision, except for the selected interpreter's
    // libraries. Check external aliases as well, including editable installs that
    // link back to project code. Never consult a live link inside the checkout.
    fn historical<'a>(&self, path: &'a SystemPath) -> Option<(&Snapshot, Cow<'a, SystemPath>)> {
        let snapshot = self.snapshot.as_deref()?;
        let path = path.simplified();
        let project_file = |path: &SystemPath| {
            snapshot.contains(path)
                && !self
                    .environment_roots
                    .iter()
                    .any(|root| path.starts_with(root))
        };
        if project_file(path) {
            return Some((snapshot, snapshot.resolve(path)));
        }
        let physical = self.external_destination(path)?;
        project_file(&physical).then(|| {
            (
                snapshot,
                Cow::Owned(snapshot.resolve(&physical).into_owned()),
            )
        })
    }

    // An editable install can link to a file or directory deleted since the
    // selected commit. Follow the link even when canonicalizing its leaf fails.
    fn external_destination(&self, path: &SystemPath) -> Option<SystemPathBuf> {
        if let Ok(physical) = self.os.canonicalize_path(path) {
            return Some(physical);
        }
        for ancestor in path.ancestors() {
            if let Ok(dest) = ancestor.as_std_path().read_link() {
                let parent = self.os.canonicalize_path(ancestor.parent()?).ok()?;
                let target = parent.join(SystemPath::from_std_path(&dest)?);
                let full = target.join(path.strip_prefix(ancestor).ok()?);
                return Some(buffer_path(&self.os, &full));
            }
            if let Ok(base) = self.os.canonicalize_path(ancestor) {
                return Some(SystemPath::absolute(
                    path.strip_prefix(ancestor).ok()?,
                    base,
                ));
            }
        }
        None
    }

    fn input(&self, path: &SystemPath) -> Option<&Buffer> {
        let (target, buffer) = self.buffer.as_deref()?;
        (target.as_path() == path).then_some(buffer)
    }

    pub fn os(&self) -> &OsSystem {
        &self.os
    }

    pub fn virtual_root(&self) -> &SystemPath {
        &self.virtual_tree.root
    }
}

// A virtual leaf need not exist. Resolve its longest existing ancestor before
// collapsing ".." so a symlink followed by ".." follows the filesystem.
pub(super) fn buffer_path(system: &OsSystem, path: &SystemPath) -> SystemPathBuf {
    for parent in path.ancestors() {
        if let Ok(base) = system.canonicalize_path(parent)
            && let Ok(suffix) = path.strip_prefix(parent)
        {
            return SystemPath::absolute(suffix, base);
        }
    }
    SystemPath::absolute(path, system.current_directory())
}

fn not_found(path: &SystemPath) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, format!("path not found: {path}"))
}

fn not_a_directory(path: &SystemPath) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotADirectory,
        format!("not a directory: {path}"),
    )
}

fn is_a_directory(path: &SystemPath) -> io::Error {
    io::Error::new(
        io::ErrorKind::IsADirectory,
        format!("is a directory: {path}"),
    )
}

impl System for OverlaySystem {
    fn source_type(&self, path: &SystemPath) -> Option<ruff_python_ast::PySourceType> {
        if crate::notebook::has_notebook_extension(path.as_std_path()) {
            return Some(ruff_python_ast::PySourceType::Ipynb);
        }
        match self.input(path)? {
            Buffer::Notebook(_) => Some(ruff_python_ast::PySourceType::Ipynb),
            Buffer::Python(_) => Some(ruff_python_ast::PySourceType::from(path.as_std_path())),
        }
    }

    fn path_metadata(&self, path: &SystemPath) -> Result<Metadata> {
        if self.input(path).is_some() {
            return Ok(Metadata::new(
                FileRevision::new(1),
                Some(0o444),
                FileType::File,
            ));
        }
        if self.virtual_tree.is_under_root(path) {
            let Some((_, node)) = self.virtual_tree.lookup(path) else {
                return Err(not_found(path));
            };
            let file_type = match node {
                VirtualNode::File(_) => FileType::File,
                VirtualNode::Directory(_) => FileType::Directory,
            };
            return Ok(Metadata::new(FileRevision::new(1), Some(0o444), file_type));
        }
        if let Some((snapshot, resolved)) = self.historical(path) {
            return snapshot.index.path_metadata(&resolved);
        }
        self.base().path_metadata(path)
    }

    fn canonicalize_path(&self, path: &SystemPath) -> Result<SystemPathBuf> {
        if self.input(path).is_some() {
            return Ok(path.to_path_buf());
        }
        if self.virtual_tree.is_under_root(path) {
            let Some((normalized, _)) = self.virtual_tree.lookup(path) else {
                return Err(not_found(path));
            };
            return Ok(normalized);
        }
        if let Some((snapshot, resolved)) = self.historical(path) {
            return snapshot.index.canonicalize_path(&resolved);
        }
        self.base().canonicalize_path(path)
    }

    fn is_same_file(&self, first: &SystemPath, second: &SystemPath) -> Result<bool> {
        if self.snapshot.is_some() || self.input(first).is_some() || self.input(second).is_some() {
            return Ok(self.canonicalize_path(first)? == self.canonicalize_path(second)?);
        }
        let first_virtual = self.virtual_tree.is_under_root(first);
        let second_virtual = self.virtual_tree.is_under_root(second);
        if first_virtual || second_virtual {
            let first_norm = if first_virtual {
                Some(
                    self.virtual_tree
                        .lookup(first)
                        .ok_or_else(|| not_found(first))?
                        .0,
                )
            } else {
                let _ = self.base().path_metadata(first)?;
                None
            };
            let second_norm = if second_virtual {
                Some(
                    self.virtual_tree
                        .lookup(second)
                        .ok_or_else(|| not_found(second))?
                        .0,
                )
            } else {
                let _ = self.base().path_metadata(second)?;
                None
            };
            return Ok(first_norm.is_some() && first_norm == second_norm);
        }
        self.base().is_same_file(first, second)
    }

    fn which(&self, binary_name: &str) -> WhichResult {
        self.base().which(binary_name)
    }

    fn command_executor(&self) -> Option<&dyn CommandExecutor> {
        self.base().command_executor()
    }

    fn read_to_string(&self, path: &SystemPath) -> Result<String> {
        if self.virtual_tree.is_under_root(path) {
            return match self.virtual_tree.lookup(path) {
                Some((_, VirtualNode::File(content))) => Ok((*content).to_string()),
                Some((_, VirtualNode::Directory(_))) => Err(is_a_directory(path)),
                None => Err(not_found(path)),
            };
        }
        if let Some(Buffer::Python(text)) = self.input(path) {
            return Ok(text.to_owned());
        }
        if let Some((snapshot, resolved)) = self.historical(path) {
            return snapshot.read(&resolved);
        }
        self.base().read_to_string(path)
    }

    fn read_to_notebook(&self, path: &SystemPath) -> std::result::Result<Notebook, NotebookError> {
        if self.virtual_tree.is_under_root(path) {
            return Err(NotebookError::from(not_found(path)));
        }
        if let Some(Buffer::Notebook(notebook)) = self.input(path) {
            return Ok(notebook.as_ref().clone());
        }
        if let Some((snapshot, resolved)) = self.historical(path) {
            return Notebook::from_source_code(&snapshot.read(&resolved)?);
        }
        self.base().read_to_notebook(path)
    }

    fn read_virtual_path_to_string(&self, path: &SystemVirtualPath) -> Result<String> {
        self.base().read_virtual_path_to_string(path)
    }

    fn read_virtual_path_to_notebook(
        &self,
        path: &SystemVirtualPath,
    ) -> std::result::Result<Notebook, NotebookError> {
        self.base().read_virtual_path_to_notebook(path)
    }

    fn current_directory(&self) -> &SystemPath {
        self.os.current_directory()
    }

    fn user_config_directory(&self) -> Option<SystemPathBuf> {
        self.base().user_config_directory()
    }

    fn cache_dir(&self) -> Option<SystemPathBuf> {
        self.base().cache_dir()
    }

    fn read_directory<'a>(
        &'a self,
        path: &SystemPath,
    ) -> Result<Box<dyn Iterator<Item = Result<DirectoryEntry>> + 'a>> {
        if self.virtual_tree.is_under_root(path) {
            let Some((normalized, node)) = self.virtual_tree.lookup(path) else {
                return Err(not_found(path));
            };
            let VirtualNode::Directory(children) = node else {
                return Err(not_a_directory(path));
            };
            let entries: Vec<Result<DirectoryEntry>> = children
                .iter()
                .map(|(name, &file_type)| Ok(DirectoryEntry::new(normalized.join(name), file_type)))
                .collect();
            return Ok(Box::new(entries.into_iter()));
        }
        if let Some((snapshot, resolved)) = self.historical(path) {
            let entries = snapshot.index.read_directory(&resolved)?;
            if resolved.as_ref() == path {
                return Ok(entries);
            }
            let parent = path.to_path_buf();
            return Ok(Box::new(entries.map(move |entry| {
                let entry = entry?;
                let name = entry
                    .path()
                    .file_name()
                    .ok_or_else(|| not_found(entry.path()))?;
                Ok(DirectoryEntry::new(parent.join(name), entry.file_type()))
            })));
        }
        self.base().read_directory(path)
    }

    fn walk_directory(&self, path: &SystemPath) -> WalkDirectoryBuilder {
        if let Some((snapshot, resolved)) = self.historical(path) {
            return snapshot.index.walk_directory(&resolved);
        }
        self.base().walk_directory(path)
    }

    fn env_var(&self, name: &str) -> std::result::Result<String, std::env::VarError> {
        self.base().env_var(name)
    }

    fn as_writable(&self) -> Option<&dyn WritableSystem> {
        None
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn dyn_clone(&self) -> Box<dyn System> {
        Box::new(self.clone())
    }
}
