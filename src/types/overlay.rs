use std::any::Any;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;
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

enum OpenNode<'a> {
    File(&'a Buffer),
    Directory(&'a BTreeMap<String, FileType>),
}

/// Lazily supplies the same editor snapshot to the check and each fix pass.
pub type BufferSource<'a> = dyn Fn() -> Arc<OpenBuffers> + Sync + 'a;

/// One immutable view of all open editor documents. The checked
/// file's private buffer takes precedence while previewing iterative fixes.
#[derive(Debug, Default)]
pub struct OpenBuffers {
    files: BTreeMap<SystemPathBuf, Buffer>,
    children: BTreeMap<SystemPathBuf, BTreeMap<String, FileType>>,
}

// LSP file URIs supply absolute paths. Anchor OsSystem at the first one
// so creating a snapshot does not depend on the server's working directory.
impl<'a> FromIterator<(&'a Path, &'a str)> for OpenBuffers {
    fn from_iter<T: IntoIterator<Item = (&'a Path, &'a str)>>(documents: T) -> Self {
        let mut system = None;
        let mut buffers = Self::default();
        for (path, text) in documents {
            let Some(path) = SystemPath::from_std_path(path).filter(|path| path.is_absolute())
            else {
                continue;
            };
            let os = system.get_or_insert_with(|| OsSystem::new(path.parent().unwrap_or(path)));
            let path = buffer_path(os, path);
            let mut kind = FileType::File;
            for child in path.ancestors() {
                let (Some(parent), Some(name)) = (child.parent(), child.file_name()) else {
                    break;
                };
                let siblings = buffers.children.entry(parent.to_path_buf()).or_default();
                if siblings.insert(name.to_owned(), kind).is_some() || os.is_directory(parent) {
                    break;
                }
                kind = FileType::Directory;
            }
            // Different URIs may name the same file. Until the aliases agree,
            // consumers must see neither version nor the underlying disk text.
            buffers
                .files
                .entry(path)
                .and_modify(|buffer| {
                    if let Buffer::Python(previous) = buffer
                        && previous != text
                    {
                        previous.clear();
                    }
                })
                .or_insert_with(|| Buffer::Python(text.to_owned()));
        }
        buffers
    }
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
    pub(super) open: Option<Arc<OpenBuffers>>,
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
            open: None,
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
    fn resolve<'a>(&self, path: &'a SystemPath) -> (Option<&Snapshot>, Cow<'a, SystemPath>) {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return (None, Cow::Borrowed(path));
        };
        let project_file = |path: &SystemPath| {
            snapshot.contains(path)
                && !self
                    .environment_roots
                    .iter()
                    .any(|root| path.starts_with(root))
        };
        let mut current = Cow::Borrowed(path.simplified());
        for _ in 0..40 {
            if project_file(&current) {
                current = snapshot.resolve(current);
                // A committed link can target an ignored module or submodule.
                // Keep its committed destination even if the live link changed.
                if project_file(&current) {
                    return (Some(snapshot), current);
                }
            }
            let Some(next) = Self::external_destination(&current) else {
                return (None, current);
            };
            current = Cow::Owned(next);
        }
        // Never follow a cycle back into the live checkout.
        (Some(snapshot), current)
    }

    fn filesystem<'a>(&self, path: &'a SystemPath) -> (&dyn System, Cow<'a, SystemPath>) {
        let (snapshot, resolved) = self.resolve(path);
        let system: &dyn System = match snapshot {
            Some(snapshot) => &snapshot.index,
            None => self.base(),
        };
        (system, resolved)
    }

    // Expand only the first external link. Its destination may itself be a
    // committed link that was deleted or retargeted in the working tree.
    fn external_destination(path: &SystemPath) -> Option<SystemPathBuf> {
        let mut prefix = std::path::PathBuf::new();
        let mut parts = path.as_std_path().components();
        while let Some(part) = parts.next() {
            prefix.push(part);
            if let Ok(target) = prefix.read_link() {
                let parent = SystemPath::from_std_path(prefix.parent()?)?;
                let target = SystemPath::from_std_path(&target)?.simplified();
                let suffix = SystemPath::from_std_path(parts.as_path())?;
                let destination = SystemPath::absolute(target, parent);
                // Joining an empty suffix appends a directory separator to a file.
                return Some(if suffix.as_str().is_empty() {
                    destination
                } else {
                    destination.join(suffix)
                });
            }
        }
        None
    }

    fn exact_node(&self, path: &SystemPath) -> Option<(&SystemPath, OpenNode<'_>)> {
        if let Some((target, buffer)) = self.buffer.as_deref()
            && target.as_path() == path
        {
            return Some((target, OpenNode::File(buffer)));
        }
        let open = self.open.as_deref()?;
        if let Some((key, file)) = open.files.get_key_value(path) {
            return Some((key, OpenNode::File(file)));
        }
        let (key, children) = open.children.get_key_value(path)?;
        Some((key, OpenNode::Directory(children)))
    }

    fn open_node(&self, path: &SystemPath) -> Option<(&SystemPath, OpenNode<'_>)> {
        self.exact_node(path).or_else(|| {
            // ty may use the import's spelling, including a symlinked parent
            // above an unsaved leaf. Never follow live aliases in Git snapshots.
            if self.open.as_ref()?.files.is_empty()
                || self.snapshot.is_some()
                || self.isolated.is_some()
                || self.virtual_tree.is_under_root(path)
            {
                return None;
            }
            self.exact_node(&buffer_path(&self.os, path))
        })
    }

    fn input(&self, path: &SystemPath) -> Option<&Buffer> {
        let (_, OpenNode::File(buffer)) = self.open_node(path)? else {
            return None;
        };
        Some(buffer)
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
        // Imported editor buffers use Ruff's normal extension-based fallback.
        let (target, buffer) = self.buffer.as_deref()?;
        if target.as_path() != path {
            return None;
        }
        match buffer {
            Buffer::Notebook(_) => Some(ruff_python_ast::PySourceType::Ipynb),
            Buffer::Python(_) => Some(ruff_python_ast::PySourceType::from(path.as_std_path())),
        }
    }

    fn path_metadata(&self, path: &SystemPath) -> Result<Metadata> {
        if let Some((_, node)) = self.open_node(path) {
            let (mode, kind) = match node {
                OpenNode::File(_) => (0o444, FileType::File),
                OpenNode::Directory(_) => (0o555, FileType::Directory),
            };
            return Ok(Metadata::new(FileRevision::new(1), Some(mode), kind));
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
        let (system, resolved) = self.filesystem(path);
        system.path_metadata(&resolved)
    }

    fn canonicalize_path(&self, path: &SystemPath) -> Result<SystemPathBuf> {
        if let Some((canonical, _)) = self.open_node(path) {
            return Ok(canonical.to_path_buf());
        }
        if self.virtual_tree.is_under_root(path) {
            let Some((normalized, _)) = self.virtual_tree.lookup(path) else {
                return Err(not_found(path));
            };
            return Ok(normalized);
        }
        let (system, resolved) = self.filesystem(path);
        system.canonicalize_path(&resolved)
    }

    fn is_same_file(&self, first: &SystemPath, second: &SystemPath) -> Result<bool> {
        if self.snapshot.is_some()
            || self.open_node(first).is_some()
            || self.open_node(second).is_some()
        {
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
        let (snapshot, resolved) = self.resolve(path);
        if let Some(snapshot) = snapshot {
            return snapshot.read(&resolved);
        }
        self.base().read_to_string(&resolved)
    }

    fn read_to_notebook(&self, path: &SystemPath) -> std::result::Result<Notebook, NotebookError> {
        if self.virtual_tree.is_under_root(path) {
            return Err(NotebookError::from(not_found(path)));
        }
        if let Some(Buffer::Notebook(notebook)) = self.input(path) {
            return Ok(notebook.as_ref().clone());
        }
        let (snapshot, resolved) = self.resolve(path);
        if let Some(snapshot) = snapshot {
            return Notebook::from_source_code(&snapshot.read(&resolved)?);
        }
        self.base().read_to_notebook(&resolved)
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
        let (system, resolved) = self.filesystem(path);
        let children = match self.open_node(path) {
            Some((_, OpenNode::Directory(children))) => Some(children),
            Some((_, OpenNode::File(_))) => return Err(not_a_directory(path)),
            None => None,
        };
        let entries: Box<dyn Iterator<Item = _>> = match system.read_directory(&resolved) {
            Err(error) if error.kind() == io::ErrorKind::NotFound && children.is_some() => {
                Box::new(std::iter::empty())
            }
            entries => entries?,
        };
        if resolved.as_ref() != path {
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
        // A newly created module or package may exist only in the editor.
        // List each child once, even when it also exists on disk.
        let entries: Box<dyn Iterator<Item = _>> = if let Some(children) = children {
            let disk = entries.filter(move |entry| {
                !matches!(entry, Ok(e) if e.path().file_name().is_some_and(|name| children.contains_key(name)))
            });
            let requested = path.to_path_buf();
            let open = children
                .iter()
                .map(move |(name, &kind)| Ok(DirectoryEntry::new(requested.join(name), kind)));
            Box::new(disk.chain(open))
        } else {
            entries
        };
        let Some((target, _)) = self.buffer.as_deref().filter(|(target, _)| {
            target.parent() == Some(path)
                && self
                    .open
                    .as_ref()
                    .is_none_or(|open| !open.files.contains_key(target))
        }) else {
            return Ok(entries);
        };
        let leaf = DirectoryEntry::new(target.to_path_buf(), FileType::File);
        Ok(Box::new(
            entries
                .filter(move |entry| !matches!(entry, Ok(e) if e.path() == target.as_path()))
                .chain(std::iter::once(Ok(leaf))),
        ))
    }

    fn walk_directory(&self, path: &SystemPath) -> WalkDirectoryBuilder {
        let (system, resolved) = self.filesystem(path);
        system.walk_directory(&resolved)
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

#[cfg(unix)]
#[test]
fn conflicting_open_aliases_mask_imports_but_keep_the_checked_buffer() {
    use crate::types::{engine::tests::Project, virtual_stub_root};
    use std::os::unix::fs::symlink;

    let project = Project::new();
    let real = project.0.join("real.py");
    let alias = project.0.join("alias.py");
    std::fs::write(&real, "disk").expect("disk module");
    symlink(&real, &alias).expect("alias");
    let cwd = SystemPath::from_std_path(&project.0).expect("UTF-8");
    let mut system = OverlaySystem::new(
        OsSystem::new(cwd),
        virtual_stub_root().to_path_buf(),
        &BTreeSet::new(),
        false,
    );
    let path = cwd.join("alias.py");
    let first = (real.as_path(), "first");
    let second = (alias.as_path(), "second");
    for (documents, expected) in [
        (vec![first, (alias.as_path(), "first")], "first"),
        (vec![first, second], ""),
        (vec![second, first], ""),
        (vec![first, second, first], ""),
        (vec![second], "second"),
    ] {
        system.open = Some(Arc::new(documents.into_iter().collect()));
        assert_eq!(system.read_to_string(&path).expect("import"), expected);
        assert_eq!(
            system
                .read_to_string(&cwd.join("real.py"))
                .expect("direct import"),
            expected
        );
    }
    system.open = Some(Arc::new([first, second].into_iter().collect()));
    let canonical = system.canonicalize_path(&path).expect("canonical path");
    system.buffer = Some(Arc::new((canonical, Buffer::Python("private".into()))));
    assert_eq!(
        system.read_to_string(&path).expect("checked buffer"),
        "private"
    );
}
