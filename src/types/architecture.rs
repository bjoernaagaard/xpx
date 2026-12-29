//! Check explicit workspace imports. The normal checker walk supplies the root;
//! transitive edges come from `ruff_db`'s source-ordered node index, cached per revision.
use std::collections::VecDeque;
use std::collections::hash_map::Entry;

use ruff_db::files::File;
use ruff_db::parsed::parsed_module;
use ruff_db::source::source_text;
use ruff_python_ast::{Alias, AnyRootNodeRef, Stmt, StmtImportFrom};
use ruff_text_size::TextRange;
use rustc_hash::FxHashMap;
use ty_module_resolver::{ModuleName, file_to_module, resolve_real_module};
use ty_python_core::ProgramFile;
use ty_python_semantic::Db;

use super::XpxDb;
use super::module_effects::first_party_runtime_file;
use super::provider::{evidence_origin, module_binding};
use crate::architecture::{Architecture, FORBIDDEN, LAYERS, contains_module};
use crate::checker::Checker;
use crate::diagnostic::{Diagnostic, Evidence, Fact};
use crate::registry::RuleMeta;

#[derive(Clone, Copy)]
struct Import<'a> {
    from: Option<&'a StmtImportFrom>,
    alias: &'a Alias,
}

#[derive(Debug, PartialEq, Eq)]
struct Edge {
    file: File,
    name: ModuleName,
    range: TextRange,
}

fn imports(stmt: &Stmt) -> impl Iterator<Item = Import<'_>> {
    let (from, names): (_, &[Alias]) = match stmt {
        Stmt::Import(i) => (None, &i.names),
        Stmt::ImportFrom(i) => (Some(i), &i.names),
        _ => (None, &[]),
    };
    names.iter().map(move |alias| Import { from, alias })
}

impl Import<'_> {
    fn resolve<'db>(self, db: &'db dyn Db, source: ProgramFile<'db>) -> Option<Edge> {
        let importer = source.as_importing_file(db);
        let module = if let Some(from) = self.from {
            let base = ModuleName::from_import_statement(db, importer, from).ok()?;
            let package = resolve_real_module(db, importer, &base)?;
            // A package attribute takes precedence over a same-named submodule.
            // Inside __init__.py itself, the import can be what binds the name.
            if package.kind(db).is_package()
                && let Some(member) = ModuleName::new(&self.alias.name)
                && let Some(child) = resolve_real_module(db, importer, &base.join(&member))
                && first_party_runtime_file(db, package).is_none_or(|file| {
                    file == source.file(db) || module_binding(db, file, &self.alias.name).is_none()
                })
            {
                child
            } else {
                package
            }
        } else {
            resolve_real_module(db, importer, &ModuleName::new(&self.alias.name)?)?
        };
        let file = first_party_runtime_file(db, module)?;
        Some(Edge {
            file,
            name: module.name(db).clone(),
            range: self.alias.range,
        })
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
            edges.extend(imports(stmt).filter_map(|import| import.resolve(db, source)));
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
        let forbidden: Vec<_> = self
            .contracts
            .forbidden
            .iter()
            .filter(|ban| {
                checker.is_rule_enabled(&FORBIDDEN)
                    && ban.from.iter().any(|pkg| contains_module(pkg, name))
            })
            .flat_map(|ban| &ban.to)
            .collect();
        if higher.is_empty() && forbidden.is_empty() {
            return;
        }

        let direct = self
            .imports
            .into_iter()
            .filter_map(|import| import.resolve(db, source))
            .collect::<Vec<_>>();
        let root = source.file(db);
        let mut queue = VecDeque::from([root]);
        let mut parents = FxHashMap::default();
        let mut findings = Vec::new();
        // FIFO and source-order edges select one shortest chain per destination,
        // independent of worker count. Never revisit a module, even through a cycle.
        while let Some(file) = queue.pop_front() {
            let edges = if file == root {
                &direct
            } else {
                dependencies(db, db.program_file(file))
            };
            for edge in edges {
                if edge.file == root {
                    continue;
                }
                let Entry::Vacant(slot) = parents.entry(edge.file) else {
                    continue;
                };
                slot.insert((file, edge));
                queue.push_back(edge.file);
                if higher.iter().any(|pkg| contains_module(pkg, &edge.name)) {
                    findings.push(violation(checker, db, &LAYERS, name, edge.file, &parents));
                }
                if forbidden.iter().any(|pkg| contains_module(pkg, &edge.name)) {
                    findings.push(violation(
                        checker, db, &FORBIDDEN, name, edge.file, &parents,
                    ));
                }
            }
        }
        for diagnostic in findings {
            checker.emit(diagnostic);
        }
    }
}

fn violation(
    checker: &Checker<'_>,
    db: &XpxDb,
    rule: &'static RuleMeta,
    root: &ModuleName,
    mut file: File,
    parents: &FxHashMap<File, (File, &Edge)>,
) -> Diagnostic {
    let mut path = Vec::new();
    while let Some(&(parent, edge)) = parents.get(&file) {
        path.push((parent, edge));
        file = parent;
    }
    path.reverse();
    let range = path
        .first()
        .expect("a violation has at least one import")
        .1
        .range;
    let mut chain = root.to_string();
    let mut evidence = Vec::with_capacity(path.len());
    for (source, edge) in path {
        chain.push_str(" -> ");
        chain.push_str(&edge.name);
        let mut hit = Evidence::new(edge.range, Fact::Note(format!("imports {}", edge.name)));
        if source != file {
            hit.origin = evidence_origin(db, source, edge.range);
        }
        evidence.push(hit);
    }
    let message = format!("{} {chain}", rule.summary);
    // Several chains can share the same first import.
    crate::baseline::capture_canonical(&message, &chain);
    let mut diagnostic = checker.diagnostic(rule, range, message);
    diagnostic.evidence = evidence;
    diagnostic
}
