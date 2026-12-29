//! The checker walk supplies the root. Transitive edges come from the cached
//! source-ordered node index in `ruff_db`.
use std::collections::VecDeque;
use std::collections::hash_map::Entry;

use anyhow::{Result, ensure};
use ruff_db::files::File;
use ruff_db::parsed::{ParsedModuleRef, parsed_module};
use ruff_db::source::source_text;
use ruff_python_ast::{Alias, AnyRootNodeRef, Stmt, StmtImportFrom};
use ruff_text_size::TextRange;
use rustc_hash::FxHashMap;
use ty_module_resolver::{
    Module, ModuleName, ModuleResolveMode, file_to_module, resolve_real_module,
    resolve_real_module_confident,
};
use ty_python_core::{ProgramFile, definition::DefinitionKind};
use ty_python_semantic::Db;

use super::XpxDb;
use super::module_effects::first_party_runtime_file;
use super::provider::{evidence_origin, runtime_bindings};
use crate::CheckOptions;
use crate::architecture::{Architecture, FORBIDDEN, LAYERS, contains_module};
use crate::checker::Checker;
use crate::diagnostic::{Diagnostic, Evidence, Fact};
use crate::registry::RuleMeta;

fn workspace_module<'db>(
    db: &'db dyn Db,
    module: Module<'db>,
    env: ty_module_resolver::ResolverEnvironment<'db>,
) -> bool {
    if module.file(db).is_some() {
        return first_party_runtime_file(db, module).is_some();
    }
    let paths = env.search_paths(db);
    module
        .package_directories(db, ModuleResolveMode::Runtime)
        .is_some_and(|dirs| {
            dirs.iter()
                .any(|dir| paths.first_party_roots().any(|root| dir.starts_with(root)))
        })
}

pub(super) fn validate_modules(db: &XpxDb, options: &CheckOptions) -> Result<()> {
    let Some(contracts) = options
        .config
        .policies
        .as_ref()
        .and_then(|p| p.architecture.as_ref())
    else {
        return Ok(());
    };
    let env = db.program().resolver_environment(db);
    let layers = contracts
        .layers
        .iter()
        .filter(|_| options.rule_set.is_enabled(&LAYERS))
        .flatten();
    let forbidden = contracts
        .forbidden
        .iter()
        .filter(|_| options.rule_set.is_enabled(&FORBIDDEN))
        .flat_map(|ban| ban.from.iter().chain(&ban.to));
    for name in layers.chain(forbidden) {
        ensure!(
            ModuleName::new(name)
                .and_then(|name| resolve_real_module_confident(db, env, &name))
                .is_some_and(|module| workspace_module(db, module, env)),
            "cannot resolve architecture module `{name}` in the workspace; check the module name and source roots (project directory and src/)"
        );
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Import<'a> {
    from: Option<&'a StmtImportFrom>,
    alias: &'a Alias,
}

#[derive(Debug, PartialEq, Eq)]
struct Edge {
    file: Option<File>,
    name: ModuleName,
    range: TextRange,
    implicit: bool,
}

fn imports(stmt: &Stmt) -> impl Iterator<Item = Import<'_>> {
    let (from, names): (_, &[Alias]) = match stmt {
        Stmt::Import(i) => (None, &i.names),
        Stmt::ImportFrom(i) => (Some(i), &i.names),
        _ => (None, &[]),
    };
    names.iter().map(move |alias| Import { from, alias })
}

/// A package global wins over a child of the same name, unless the binding
/// simply exposes that child. Even multiple possible globals can shadow it.
fn shadows_child(db: &dyn Db, file: File, child: &ModuleName) -> bool {
    let source = db.program_file(file);
    let parsed = parsed_module(db, source.python_file(db)).load(db);
    let name = child.last_component();
    runtime_bindings(db, file, name, &parsed)
        .flatten()
        .any(|def| !reexports_child(db, source, def.kind(db), &parsed, child))
}

fn reexports_child<'db>(
    db: &'db dyn Db,
    source: ProgramFile<'db>,
    kind: &DefinitionKind<'db>,
    parsed: &ParsedModuleRef,
    child: &ModuleName,
) -> bool {
    let from = match kind {
        DefinitionKind::Import(import) => {
            return import.alias(parsed).name.as_str() == child.as_str();
        }
        DefinitionKind::ImportFrom(import) => import.import(parsed),
        DefinitionKind::ImportFromSubmodule(import) => import.import(parsed),
        _ => return false,
    };
    let Ok(base) = ModuleName::from_import_statement(db, source.as_importing_file(db), from) else {
        return false;
    };
    base.starts_with(child)
        || matches!(kind, DefinitionKind::ImportFrom(import)
        if import.alias(parsed).name.as_str() == child.last_component() && child.parent().as_ref() == Some(&base))
}

impl Import<'_> {
    fn resolve<'db>(self, db: &'db dyn Db, source: ProgramFile<'db>) -> Option<Module<'db>> {
        let importer = source.as_importing_file(db);
        let Some(from) = self.from else {
            return resolve_real_module(db, importer, &ModuleName::new(&self.alias.name)?);
        };
        let base = ModuleName::from_import_statement(db, importer, from).ok()?;
        let package = resolve_real_module(db, importer, &base)?;
        if package.kind(db).is_package()
            && let Some(member) = ModuleName::new(&self.alias.name)
            && let Some(child) = resolve_real_module(db, importer, &base.join(&member))
            && first_party_runtime_file(db, package).is_none_or(|file| {
                file == source.file(db) || !shadows_child(db, file, child.name(db))
            })
        {
            return Some(child);
        }
        Some(package)
    }

    fn add_edges<'db>(self, db: &'db dyn Db, source: ProgramFile<'db>, edges: &mut Vec<Edge>) {
        let Some(module) = self
            .resolve(db, source)
            .filter(|m| workspace_module(db, *m, source.resolver_environment(db)))
        else {
            return;
        };
        let range = self.alias.range;
        let name = module.name(db);
        edges.push(Edge {
            file: module.file(db),
            name: name.clone(),
            range,
            implicit: false,
        });
        // Importing a dotted name also runs new package initializers. Shared
        // ancestors were already loaded before this module began executing.
        let importer = file_to_module(db, source.resolver_file(db));
        for parent in name.ancestors().skip(1) {
            if importer.is_some_and(|m| m.name(db).starts_with(&parent)) {
                break;
            }
            if let Some(package) = resolve_real_module(db, source.as_importing_file(db), &parent)
                && let Some(file) = first_party_runtime_file(db, package)
            {
                edges.push(Edge {
                    file: Some(file),
                    name: parent,
                    range,
                    implicit: true,
                });
            }
        }
    }
}

#[salsa::tracked(returns(ref))]
fn dependencies<'db>(db: &'db dyn Db, source: ProgramFile<'db>) -> Vec<Edge> {
    if source_text(db, source.file(db)).read_error().is_some() {
        return Vec::new();
    }
    let parsed = parsed_module(db, source.python_file(db)).load(db);
    if !parsed.errors().is_empty() {
        return Vec::new();
    }
    // A star import can have no bindings. Read import statements from the
    // index, not the symbol table, without another AST visit or token parse.
    let mut edges = Vec::new();
    let count = u32::try_from(parsed.node_count()).expect("Ruff node indices fit in u32");
    for id in 0..count {
        if let AnyRootNodeRef::Stmt(stmt) = parsed.get_by_index(id.into()) {
            for import in imports(stmt) {
                import.add_edges(db, source, &mut edges);
            }
        }
    }
    edges
}

pub(crate) struct ImportGraph<'a> {
    contracts: &'a Architecture,
    imports: Vec<Import<'a>>,
}

impl<'a> ImportGraph<'a> {
    pub fn new(contracts: &'a Architecture) -> Self {
        Self {
            contracts,
            imports: Vec::new(),
        }
    }

    pub fn collect(&mut self, stmt: &'a Stmt) {
        self.imports.extend(imports(stmt));
    }

    pub fn report(self, checker: &mut Checker<'_>) {
        if self.imports.is_empty() {
            return;
        }
        let Some(facts) = checker.facts() else { return };
        let provider = facts.provider();
        let db = provider.db();
        let source = provider.program_file();
        let Some(module) = file_to_module(db, source.resolver_file(db)) else {
            return;
        };
        let name = module.name(db);
        let layers = self.contracts.layers.as_deref().unwrap_or_default();
        let higher = layers
            .iter()
            .position(|layer| contains_module(layer, name))
            .filter(|_| checker.is_rule_enabled(&LAYERS))
            .map_or(&[][..], |index| &layers[..index]);

        let forbidden = self.contracts.forbidden.iter().filter(|ban| {
            checker.is_rule_enabled(&FORBIDDEN)
                && ban.from.iter().any(|pkg| contains_module(pkg, name))
        });
        let mut contracts = forbidden
            .map(|ban| (&FORBIDDEN, ban.to.as_slice()))
            .chain((!higher.is_empty()).then_some((&LAYERS, higher)))
            .peekable();
        if contracts.peek().is_none() {
            return;
        }
        let mut direct = Vec::new();
        for import in self.imports {
            import.add_edges(db, source, &mut direct);
        }
        let mut findings = Vec::new();
        let mut reported = rustc_hash::FxHashSet::default();
        for (rule, targets) in contracts {
            walk(db, name, &direct, targets, |path| {
                if reported.insert((rule.id, path[0].name.as_str())) {
                    findings.push(violation(checker, db, rule, name, path));
                }
            });
        }
        for diagnostic in findings {
            checker.emit(diagnostic);
        }
    }
}

/// Each contract has its own frontier: crossing one boundary must not hide
/// a different ban further down the same path.
fn walk<'a>(
    db: &'a XpxDb,
    root: &ModuleName,
    direct: &'a [Edge],
    targets: &[String],
    mut report: impl FnMut(Vec<&'a Edge>),
) {
    let mut queue = VecDeque::from([(None, direct)]);
    let mut parents: FxHashMap<&ModuleName, Option<&Edge>> = FxHashMap::default();
    while let Some((parent, edges)) = queue.pop_front() {
        for edge in edges {
            if &edge.name == root {
                continue;
            }
            let blocked = targets.iter().any(|pkg| contains_module(pkg, &edge.name));
            if blocked && edge.implicit {
                // The explicit child already reports this boundary.
                continue;
            }
            let Entry::Vacant(slot) = parents.entry(&edge.name) else {
                continue;
            };
            slot.insert(parent);
            if blocked {
                let mut path = vec![edge];
                let mut cursor = parent;
                while let Some(previous) = cursor {
                    path.push(previous);
                    cursor = parents[&previous.name];
                }
                report(path);
            } else if let Some(file) = edge.file {
                let target = db.program_file(file);
                let next = dependencies(db, target);
                parsed_module(db, target.python_file(db)).clear_if_closed(db);
                queue.push_back((Some(edge), next));
            }
        }
    }
}

fn violation(
    checker: &Checker<'_>,
    db: &XpxDb,
    rule: &'static RuleMeta,
    root: &ModuleName,
    path: Vec<&Edge>,
) -> Diagnostic {
    let range = path
        .last()
        .expect("a violation has at least one import")
        .range;
    let destination = &path[0].name;
    let mut chain = root.to_string();
    let mut evidence = Vec::with_capacity(path.len());
    let mut origin = None;
    for edge in path.into_iter().rev() {
        chain.push_str(" -> ");
        chain.push_str(&edge.name);
        let mut hit = Evidence::new(edge.range, Fact::Note(format!("imports {}", edge.name)));
        hit.origin = origin.and_then(|file| evidence_origin(db, file, edge.range));
        evidence.push(hit);
        origin = edge.file;
    }
    let message = format!("{} {chain}", rule.summary);
    crate::baseline::capture_canonical(&message, destination);
    let mut diagnostic = checker.diagnostic(rule, range, message);
    diagnostic.evidence = evidence;
    diagnostic
}
