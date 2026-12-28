use std::any::Any;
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

/// Cross-platform [`System`] overlaying an immutable virtual stub directory on top of [`OsSystem`].
///
/// Implements [`System`] directly without delegating Windows paths to `MemoryFileSystem`.
#[derive(Debug, Clone)]
pub struct OverlaySystem {
    os: OsSystem,
    virtual_tree: Arc<VirtualStubTree>,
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
        Self { os, virtual_tree }
    }

    pub fn virtual_root(&self) -> &SystemPath {
        &self.virtual_tree.root
    }

    pub fn os(&self) -> &OsSystem {
        &self.os
    }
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
    fn path_metadata(&self, path: &SystemPath) -> Result<Metadata> {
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
        self.os.path_metadata(path)
    }

    fn canonicalize_path(&self, path: &SystemPath) -> Result<SystemPathBuf> {
        if self.virtual_tree.is_under_root(path) {
            let Some((normalized, _)) = self.virtual_tree.lookup(path) else {
                return Err(not_found(path));
            };
            return Ok(normalized);
        }
        self.os.canonicalize_path(path)
    }

    fn is_same_file(&self, first: &SystemPath, second: &SystemPath) -> Result<bool> {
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
                let _ = self.os.path_metadata(first)?;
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
                let _ = self.os.path_metadata(second)?;
                None
            };
            return Ok(first_norm.is_some() && first_norm == second_norm);
        }
        self.os.is_same_file(first, second)
    }

    fn which(&self, binary_name: &str) -> WhichResult {
        self.os.which(binary_name)
    }

    fn command_executor(&self) -> Option<&dyn CommandExecutor> {
        self.os.command_executor()
    }

    fn read_to_string(&self, path: &SystemPath) -> Result<String> {
        if self.virtual_tree.is_under_root(path) {
            return match self.virtual_tree.lookup(path) {
                Some((_, VirtualNode::File(content))) => Ok((*content).to_string()),
                Some((_, VirtualNode::Directory(_))) => Err(is_a_directory(path)),
                None => Err(not_found(path)),
            };
        }
        self.os.read_to_string(path)
    }

    fn read_to_notebook(&self, path: &SystemPath) -> std::result::Result<Notebook, NotebookError> {
        if self.virtual_tree.is_under_root(path) {
            return Err(NotebookError::from(not_found(path)));
        }
        self.os.read_to_notebook(path)
    }

    fn read_virtual_path_to_string(&self, path: &SystemVirtualPath) -> Result<String> {
        self.os.read_virtual_path_to_string(path)
    }

    fn read_virtual_path_to_notebook(
        &self,
        path: &SystemVirtualPath,
    ) -> std::result::Result<Notebook, NotebookError> {
        self.os.read_virtual_path_to_notebook(path)
    }

    fn current_directory(&self) -> &SystemPath {
        self.os.current_directory()
    }

    fn user_config_directory(&self) -> Option<SystemPathBuf> {
        self.os.user_config_directory()
    }

    fn cache_dir(&self) -> Option<SystemPathBuf> {
        self.os.cache_dir()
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
        self.os.read_directory(path)
    }

    fn walk_directory(&self, path: &SystemPath) -> WalkDirectoryBuilder {
        self.os.walk_directory(path)
    }

    fn env_var(&self, name: &str) -> std::result::Result<String, std::env::VarError> {
        self.os.env_var(name)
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
