//! Import-time side effects reachable through executable first-party imports.
//!
//! Each file is summarized once by a Salsa query as an ordered list of steps, and a second query
//! replays those summaries in Python's import order. Salsa owns both caches, so results are keyed
//! by file and revision. The replay is a plain walk (never a recursive query), so an import cycle
//! can neither cache nor observe a half-finished result.

use std::collections::BTreeSet;

use ruff_db::files::File;
use ruff_db::parsed::parsed_module;
use ruff_db::source::source_text;
use ruff_python_ast as ast;
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_pattern};
use rustc_hash::FxHashMap;
use ty_module_resolver::{Module, ModuleName, SearchPath, file_to_module, resolve_real_module};
use ty_python_core::ProgramFile;
use ty_python_semantic::types::TypeDefinition;
use ty_python_semantic::{Db as SemanticDb, HasType, SemanticModel};

use crate::types::db::XpxDb;
use crate::types::provenance::has_star_or_kw_spread;

const MAX_IMPORT_MODULES: usize = 512;

/// Whether [`collect_imported_side_effects`] finished walking all reachable first-party imports.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ImportWalkStatus {
    #[default]
    Complete,
    /// Traversal stopped early or could not inspect a reachable import due to module cap,
    /// unreadable file, syntax error, or unresolved relative import.
    Incomplete,
}

/// How certain it is that an import-time assignment ran.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EffectCertainty {
    #[default]
    NotSet,
    /// The assignment sits on a conditional path or goes through a possibly rebound alias.
    Maybe,
    Definite,
}

impl EffectCertainty {
    pub fn may_be_set(self) -> bool {
        self != Self::NotSet
    }

    pub fn is_definite(self) -> bool {
        self == Self::Definite
    }
}

/// The pandas plotting backend after all reachable imports ran. The last write wins.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PandasPlottingBackend {
    /// No reachable module selects a backend, so pandas keeps its matplotlib default.
    #[default]
    Unset,
    Plotly,
    /// A literal backend other than plotly, or a reset to the default.
    Other,
    /// A computed value, or conditional writes that disagree.
    Unknown,
}

impl PandasPlottingBackend {
    pub fn is_plotly(self) -> bool {
        self == Self::Plotly
    }
}

/// Side effects discovered across executable transitive first-party imports and ancestor
/// package `__init__.py` modules via `ty_module_resolver::resolve_real_module`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ImportedSideEffects {
    /// `plotly.io.templates.default = ...` (applies to both `px` and `go.Figure`).
    pub plotly_global_template: EffectCertainty,
    /// `plotly.express.defaults.template = ...` (applies ONLY to `px`, NOT `go.Figure`).
    pub plotly_express_template: EffectCertainty,
    /// `pandas.options.plotting.backend = ...` or `pd.set_option("plotting.backend", ...)`.
    pub pandas_plotting_backend: PandasPlottingBackend,
    /// Sorted list of visited runtime module names (for deterministic testing & evidence).
    pub visited_modules: Vec<String>,
    /// Whether the import walk completed or was truncated/blocked by errors.
    pub status: ImportWalkStatus,
}

/// Walks executable first-party imports and enclosing package `__init__.py` files using
/// `resolve_real_module` (NOT typing-mode `resolve_module`). Cached by Salsa per file and revision.
///
/// Follows import-time statements only: effects inside functions that a module calls while it is
/// imported are not reported. Skips third-party `site-packages`, stubs and the standard library, and caps visited modules at
/// `MAX_IMPORT_MODULES`.
pub fn collect_imported_side_effects<'db>(
    db: &'db XpxDb,
    program_file: ProgramFile<'db>,
) -> &'db ImportedSideEffects {
    imported_side_effects(db, program_file)
}

#[salsa::tracked(returns(ref))]
fn imported_side_effects<'db>(
    db: &'db dyn SemanticDb,
    entry: ProgramFile<'db>,
) -> ImportedSideEffects {
    let mut replay = ImportReplay {
        db,
        entry,
        effects: ImportedSideEffects::default(),
        backends: vec![PandasPlottingBackend::Unset],
        runs: FxHashMap::default(),
        visited_modules: BTreeSet::new(),
    };
    let mode = RunMode {
        certain: true,
        replayed: false,
    };
    replay.run_ancestor_packages(entry, mode);
    replay.run_module(entry, mode);
    replay.effects.pandas_plotting_backend = match replay.backends.as_slice() {
        [only] => *only,
        _ => PandasPlottingBackend::Unknown,
    };
    replay.effects.visited_modules = replay.visited_modules.into_iter().collect();
    replay.effects
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RunMode {
    /// The module certainly runs before the entry module finishes importing.
    certain: bool,
    /// An earlier conditional import may already have run the module, so write order is unknown.
    replayed: bool,
}

struct ImportReplay<'db> {
    db: &'db dyn SemanticDb,
    entry: ProgramFile<'db>,
    effects: ImportedSideEffects,
    /// Every pandas backend that may be selected at this point. Empty once
    /// the pandas option API itself has been overwritten, even in an import.
    backends: Vec<PandasPlottingBackend>,
    /// Files already run, mapped to whether that run was certain.
    runs: FxHashMap<File, bool>,
    visited_modules: BTreeSet<String>,
}

impl<'db> ImportReplay<'db> {
    fn run_module(&mut self, program_file: ProgramFile<'db>, mut mode: RunMode) {
        let db = self.db;
        let file = program_file.file(db);
        match self.runs.get(&file) {
            Some(true) => return,
            Some(false) if !mode.certain => return,
            Some(false) => mode.replayed = true,
            None if self.runs.len() >= MAX_IMPORT_MODULES => {
                self.effects.status = ImportWalkStatus::Incomplete;
                return;
            }
            None => {}
        }
        // Python registers a module before running it, so a cyclic import does not run it again.
        self.runs.insert(file, mode.certain);
        if let Some(module) = file_to_module(db, program_file.resolver_file(db)) {
            self.visited_modules
                .insert(module.name(db).as_str().to_string());
        }

        let summary = module_import_summary(db, program_file);
        if program_file != self.entry {
            // Only the summary is needed from here on, so release the AST to bound peak RSS. The
            // entry keeps its AST because the checker still reads it (single-parse invariant).
            parsed_module(db, program_file.python_file(db)).clear_if_closed(db);
        }
        if summary.blocked {
            self.effects.status = ImportWalkStatus::Incomplete;
        }
        for step in &summary.steps {
            let certain = match step.when {
                Execution::Always => mode.certain,
                Execution::Maybe => false,
                Execution::MainOnly if program_file == self.entry => false,
                Execution::MainOnly => continue,
            };
            let step_mode = RunMode { certain, ..mode };
            match &step.action {
                Action::Import(target) => self.run_import(program_file, target, step_mode),
                Action::Set(effect) => self.apply(*effect, step_mode),
            }
        }
    }

    fn apply(&mut self, effect: Effect, mode: RunMode) {
        let certainty = if mode.certain {
            EffectCertainty::Definite
        } else {
            EffectCertainty::Maybe
        };
        let effects = &mut self.effects;
        match effect {
            Effect::GlobalTemplate => {
                effects.plotly_global_template = effects.plotly_global_template.max(certainty);
            }
            Effect::ExpressTemplate => {
                effects.plotly_express_template = effects.plotly_express_template.max(certainty);
            }
            Effect::PandasOptionsOverwritten => self.backends.clear(),
            Effect::PandasBackend(value) => {
                if self.backends.is_empty() {
                    return;
                }
                if mode.certain {
                    // An earlier run may have come before later writes, so only `Unset` is over.
                    self.backends.retain(|backend| {
                        mode.replayed && *backend != PandasPlottingBackend::Unset
                    });
                }
                if !self.backends.contains(&value) {
                    self.backends.push(value);
                }
            }
        }
    }

    fn run_import(&mut self, importer: ProgramFile<'db>, target: &ImportTarget, mode: RunMode) {
        let db = self.db;
        let importing_file = importer.as_importing_file(db);
        let resolved = ModuleName::from_identifier_parts(
            db,
            importing_file,
            target.module.as_deref(),
            target.level,
        )
        .ok()
        .and_then(|name| resolve_real_module(db, importing_file, &name));
        let Some(module) = resolved else {
            if target.level > 0 && target.required {
                self.effects.status = ImportWalkStatus::Incomplete;
            }
            return;
        };
        if let Some(file) = first_party_runtime_file(db, module) {
            let target_file = importer.program(db).program_file(db, file);
            self.run_ancestor_packages(target_file, mode);
            self.run_module(target_file, mode);
        }
    }

    fn run_ancestor_packages(&mut self, program_file: ProgramFile<'db>, mode: RunMode) {
        let db = self.db;
        let Some(module) = file_to_module(db, program_file.resolver_file(db)) else {
            return;
        };
        let mut ancestors: Vec<ModuleName> =
            std::iter::successors(module.name(db).parent(), ModuleName::parent).collect();
        ancestors.reverse();
        let importing = program_file.as_importing_file(db);
        for parent in ancestors {
            if let Some(package) = resolve_real_module(db, importing, &parent)
                && let Some(file) = first_party_runtime_file(db, package)
            {
                self.run_module(program_file.program(db).program_file(db, file), mode);
            }
        }
    }
}

fn first_party_runtime_file(db: &dyn SemanticDb, module: Module<'_>) -> Option<File> {
    let file = module.file(db)?;
    let is_runtime = !file.is_stub(db) && !file.path(db).is_vendored_path();
    let is_first_party = module
        .search_path(db)
        .is_some_and(SearchPath::is_first_party);
    (is_runtime && is_first_party).then_some(file)
}

/// The import-time behavior of one module, in source order.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct ModuleSummary {
    steps: Vec<Step>,
    /// The module could not be read or parsed.
    blocked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Step {
    when: Execution,
    action: Action,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Execution {
    Always,
    Maybe,
    /// Under `if __name__ == "__main__":`, which never runs in an imported module.
    MainOnly,
}

impl Execution {
    fn conditional(self) -> Self {
        match self {
            Self::Always | Self::Maybe => Self::Maybe,
            Self::MainOnly => Self::MainOnly,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Action {
    Import(ImportTarget),
    Set(Effect),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Effect {
    GlobalTemplate,
    ExpressTemplate,
    PandasBackend(PandasPlottingBackend),
    PandasOptionsOverwritten,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ImportTarget {
    module: Option<String>,
    level: u32,
    required: bool,
}

#[salsa::tracked(returns(ref))]
fn module_import_summary<'db>(
    db: &'db dyn SemanticDb,
    program_file: ProgramFile<'db>,
) -> ModuleSummary {
    let blocked = ModuleSummary {
        steps: Vec::new(),
        blocked: true,
    };
    let file = program_file.file(db);
    if source_text(db, file).read_error().is_some() {
        return blocked;
    }
    let parsed = parsed_module(db, program_file.python_file(db)).load(db);
    if !parsed.errors().is_empty() {
        return blocked;
    }
    let importing = program_file.as_importing_file(db);
    let is_library = |name: &str| {
        ModuleName::new(name)
            .and_then(|name| resolve_real_module(db, importing, &name))
            .is_none_or(|module| first_party_runtime_file(db, module).is_none())
    };
    let mut walker = SummaryWalker {
        model: SemanticModel::new(db, program_file),
        env: AliasEnv {
            names: FxHashMap::default(),
            unbound: OTHER,
        },
        summary: ModuleSummary::default(),
        plotly_is_library: is_library("plotly"),
        pandas_is_library: is_library("pandas"),
    };
    walker.walk(&parsed.syntax().body, Execution::Always);
    walker.summary
}

/// Set of library objects that a module-level name may refer to, as bit flags.
type Refs = u16;

const OTHER: Refs = 1;
const PLOTLY: Refs = 1 << 1;
const PLOTLY_IO: Refs = 1 << 2;
const PLOTLY_EXPRESS: Refs = 1 << 3;
const PLOTLY_TEMPLATES: Refs = 1 << 4;
const EXPRESS_DEFAULTS: Refs = 1 << 5;
const PANDAS: Refs = 1 << 6;
const PANDAS_OPTIONS: Refs = 1 << 7;
const PANDAS_PLOTTING: Refs = 1 << 8;
const PANDAS_SET_OPTION: Refs = 1 << 9;
const PANDAS_RESET_OPTION: Refs = 1 << 10;
/// An object from another module, which may re-export a library module. `ty` resolves it on use.
const IMPORTED: Refs = 1 << 11;

/// Attribute steps between tracked library objects.
const ATTRIBUTE_STEPS: &[(Refs, &str, Refs)] = &[
    (PLOTLY, "io", PLOTLY_IO),
    (PLOTLY, "express", PLOTLY_EXPRESS),
    (PLOTLY_IO, "templates", PLOTLY_TEMPLATES),
    (PLOTLY_EXPRESS, "defaults", EXPRESS_DEFAULTS),
    (PANDAS, "options", PANDAS_OPTIONS),
    (PANDAS_OPTIONS, "plotting", PANDAS_PLOTTING),
    (PANDAS, "set_option", PANDAS_SET_OPTION),
    (PANDAS, "reset_option", PANDAS_RESET_OPTION),
];

fn attribute_refs(base: Refs, attr: &str) -> Refs {
    let mut known = 0;
    let mut refs = 0;
    for &(from, name, to) in ATTRIBUTE_STEPS {
        if base & from != 0 && name == attr {
            known |= from;
            refs |= to;
        }
    }
    if base & IMPORTED != 0 {
        known |= IMPORTED;
        refs |= IMPORTED;
    }
    if base & !known != 0 {
        refs | OTHER
    } else {
        refs
    }
}

fn module_refs(module: &str) -> Refs {
    let mut parts = module.split('.');
    let root = match parts.next() {
        Some("plotly") => PLOTLY,
        Some("pandas") => PANDAS,
        _ => OTHER,
    };
    parts.fold(root, attribute_refs)
}

/// Flow-sensitive map from module-level names to the library objects they may hold.
#[derive(Clone)]
struct AliasEnv<'ast> {
    names: FxHashMap<&'ast str, Refs>,
    /// What a name without an entry may hold. A star import can bind any of them.
    unbound: Refs,
}

impl<'ast> AliasEnv<'ast> {
    fn get(&self, name: &str) -> Refs {
        self.names.get(name).copied().unwrap_or(self.unbound)
    }

    fn bind(&mut self, name: &'ast str, refs: Refs) {
        self.names.insert(name, refs);
    }

    /// Merges a second control-flow path into this one.
    fn join(&mut self, other: &Self) {
        for (name, refs) in &mut self.names {
            *refs |= other.get(name);
        }
        for (&name, &refs) in &other.names {
            let unbound = self.unbound;
            self.names.entry(name).or_insert(refs | unbound);
        }
        self.unbound |= other.unbound;
    }

    fn resolve(&self, expr: &ast::Expr) -> Refs {
        match expr {
            ast::Expr::Name(name) => self.get(name.id.as_str()),
            ast::Expr::Attribute(attr) => {
                attribute_refs(self.resolve(&attr.value), attr.attr.as_str())
            }
            ast::Expr::If(conditional) => {
                self.resolve(&conditional.body) | self.resolve(&conditional.orelse)
            }
            ast::Expr::Named(named) => self.resolve(&named.value),
            _ => OTHER,
        }
    }
}

struct SummaryWalker<'db, 'ast> {
    model: SemanticModel<'db>,
    env: AliasEnv<'ast>,
    summary: ModuleSummary,
    /// False when a first-party module shadows the library of the same name.
    plotly_is_library: bool,
    pandas_is_library: bool,
}

/// What is statically known about an `if` test at import time.
enum StaticTest {
    True,
    False,
    MainGuard,
    Unknown,
}

fn static_test(test: &ast::Expr) -> StaticTest {
    match test {
        ast::Expr::BooleanLiteral(literal) if literal.value => StaticTest::True,
        ast::Expr::BooleanLiteral(_) => StaticTest::False,
        ast::Expr::Name(name) if name.id.as_str() == "TYPE_CHECKING" => StaticTest::False,
        ast::Expr::Attribute(attr) if attr.attr.as_str() == "TYPE_CHECKING" => StaticTest::False,
        ast::Expr::UnaryOp(unary) if unary.op == ast::UnaryOp::Not => {
            match static_test(&unary.operand) {
                StaticTest::True => StaticTest::False,
                StaticTest::False => StaticTest::True,
                StaticTest::MainGuard | StaticTest::Unknown => StaticTest::Unknown,
            }
        }
        ast::Expr::Compare(compare)
            if matches!(*compare.ops, [ast::CmpOp::Eq]) && is_main_guard(&compare.operands) =>
        {
            StaticTest::MainGuard
        }
        _ => StaticTest::Unknown,
    }
}

/// Matches the operands of `__name__ == "__main__"`, in either order.
fn is_main_guard(operands: &[ast::Expr]) -> bool {
    let [left, right] = operands else {
        return false;
    };
    let is_name = |e: &ast::Expr| e.as_name_expr().is_some_and(|n| n.id == "__name__");
    let is_main = |e: &ast::Expr| {
        e.as_string_literal_expr()
            .is_some_and(|s| s.value.to_str() == "__main__")
    };
    (is_name(left) && is_main(right)) || (is_main(left) && is_name(right))
}

impl<'ast> SummaryWalker<'_, 'ast> {
    fn push(&mut self, when: Execution, action: Action) {
        self.summary.steps.push(Step { when, action });
    }

    fn walk(&mut self, stmts: &'ast [ast::Stmt], when: Execution) {
        for stmt in stmts {
            self.walk_statement(stmt, when);
        }
    }

    /// Walks a block that may not run, or may not finish, and merges its bindings.
    fn walk_optional(&mut self, stmts: &'ast [ast::Stmt], when: Execution) {
        let before = self.env.clone();
        self.walk(stmts, when.conditional());
        self.env.join(&before);
    }

    fn walk_statement(&mut self, stmt: &'ast ast::Stmt, when: Execution) {
        match stmt {
            ast::Stmt::Import(import) => self.walk_import(import, when),
            ast::Stmt::ImportFrom(import) => self.walk_import_from(import, when),
            ast::Stmt::Assign(assign) => {
                self.unbind_names_in_expr(&assign.value);
                self.walk_option_calls(&assign.value, when);
                for target in &assign.targets {
                    self.assign(target, &assign.value, when);
                }
            }
            ast::Stmt::AnnAssign(assign) => {
                if let Some(value) = assign.value.as_deref() {
                    self.unbind_names_in_expr(value);
                    self.assign(&assign.target, value, when);
                }
            }
            ast::Stmt::Expr(statement) => {
                self.unbind_names_in_expr(&statement.value);
                self.walk_option_calls(&statement.value, when);
            }
            ast::Stmt::AugAssign(assign) if assign.target.is_attribute_expr() => {
                self.unbind_names_in_expr(&assign.value);
                // The result depends on the old value, just as if the target were assigned to itself.
                self.assign(&assign.target, &assign.target, when);
            }
            ast::Stmt::If(if_stmt) => self.walk_if(if_stmt, when),
            ast::Stmt::Try(try_stmt) => self.walk_try(try_stmt, when),
            ast::Stmt::With(with_stmt) => {
                for item in &with_stmt.items {
                    if let Some(vars) = item.optional_vars.as_deref() {
                        self.unbind_names_in_expr(vars);
                    }
                }
                // A context manager such as `contextlib.suppress` can cut the block short.
                self.walk_optional(&with_stmt.body, when);
            }
            ast::Stmt::For(for_stmt) => {
                let before = self.env.clone();
                self.unbind_names_in_expr(&for_stmt.target);
                self.walk_optional(&for_stmt.body, when);
                self.walk_optional(&for_stmt.orelse, when);
                self.env.join(&before);
            }
            ast::Stmt::While(while_stmt) => {
                self.unbind_names_in_expr(&while_stmt.test);
                self.walk_optional(&while_stmt.body, when);
                self.walk_optional(&while_stmt.orelse, when);
            }
            ast::Stmt::Match(match_stmt) => self.walk_match(match_stmt, when),
            ast::Stmt::ClassDef(class) => {
                // A class body runs at import time, and its names stay inside the class.
                let outer = self.env.clone();
                self.walk(&class.body, when);
                self.env = outer;
                self.env.bind(class.name.as_str(), OTHER);
            }
            ast::Stmt::FunctionDef(function) => self.env.bind(function.name.as_str(), OTHER),
            _ => {
                let mut unbinder = Unbinder { env: &mut self.env };
                unbinder.visit_stmt(stmt);
            }
        }
    }

    /// Finds option calls whose result a statement drops or stores, such as
    /// `flag and pd.set_option(...)`.
    fn walk_option_calls(&mut self, expr: &'ast ast::Expr, when: Execution) {
        match expr {
            ast::Expr::Call(call) => self.walk_option_call(call, when),
            ast::Expr::BoolOp(bool_op) => {
                for value in &bool_op.values {
                    self.walk_option_calls(value, when.conditional());
                }
            }
            ast::Expr::If(conditional) => {
                self.walk_option_calls(&conditional.body, when.conditional());
                self.walk_option_calls(&conditional.orelse, when.conditional());
            }
            _ => {}
        }
    }

    /// Resolves `expr` to library objects. Names from other modules are resolved by `ty`, which
    /// follows re-exports such as `from common import pio`.
    fn library_refs(&self, expr: &ast::Expr) -> Refs {
        let refs = self.env.resolve(expr);
        if refs & IMPORTED == 0 {
            return refs;
        }
        let db = self.model.db();
        let env = self.model.program_environment();
        let mut path = Vec::new();
        let mut base = expr;
        let inferred = loop {
            let definition = base
                .inferred_type(&self.model)
                .and_then(|ty| ty.definition(db, &env));
            if let Some(TypeDefinition::Module(module)) = definition {
                let module = module.name(db).as_str();
                let root = if self.is_tracked_library(module) {
                    module_refs(module)
                } else {
                    OTHER
                };
                break path.into_iter().rev().fold(root, attribute_refs);
            }
            let ast::Expr::Attribute(attr) = base else {
                break OTHER;
            };
            path.push(attr.attr.as_str());
            base = &attr.value;
        };
        (refs & !IMPORTED) | inferred
    }

    fn walk_if(&mut self, if_stmt: &'ast ast::StmtIf, when: Execution) {
        let first = std::iter::once((Some(if_stmt.test.as_ref()), if_stmt.body.as_slice()));
        let rest = if_stmt
            .elif_else_clauses
            .iter()
            .map(|clause| (clause.test.as_ref(), clause.body.as_slice()));

        let mut reach = when;
        let mut merged: Option<AliasEnv<'ast>> = None;
        let mut falls_through = true;
        for (test, body) in first.chain(rest) {
            if let Some(test) = test {
                self.unbind_names_in_expr(test);
            }
            let outcome = test.map_or(StaticTest::True, static_test);
            let body_when = match outcome {
                StaticTest::False => continue,
                StaticTest::True => reach,
                StaticTest::MainGuard => Execution::MainOnly,
                StaticTest::Unknown => reach.conditional(),
            };
            let before = self.env.clone();
            self.walk(body, body_when);
            let after = std::mem::replace(&mut self.env, before);
            match &mut merged {
                Some(env) => env.join(&after),
                None => merged = Some(after),
            }
            if matches!(outcome, StaticTest::True) {
                falls_through = false;
                break;
            }
            reach = reach.conditional();
        }
        if let Some(merged) = merged {
            if falls_through {
                self.env.join(&merged);
            } else {
                self.env = merged;
            }
        }
    }

    fn walk_try(&mut self, try_stmt: &'ast ast::StmtTry, when: Execution) {
        if try_stmt.handlers.is_empty() {
            // Without a handler, a failing body also fails the import.
            self.walk(&try_stmt.body, when);
        } else {
            let before = self.env.clone();
            self.walk(&try_stmt.body, when.conditional());
            let mut raised = self.env.clone();
            raised.join(&before);
            self.walk(&try_stmt.orelse, when.conditional());
            let mut merged = self.env.clone();
            for handler in &try_stmt.handlers {
                let ast::ExceptHandler::ExceptHandler(handler) = handler;
                self.env = raised.clone();
                if let Some(name) = &handler.name {
                    self.env.bind(name.as_str(), OTHER);
                }
                self.walk(&handler.body, when.conditional());
                if let Some(name) = &handler.name {
                    self.env.bind(name.as_str(), OTHER);
                }
                merged.join(&self.env);
            }
            self.env = merged;
        }
        self.walk(&try_stmt.finalbody, when);
    }

    fn walk_match(&mut self, match_stmt: &'ast ast::StmtMatch, when: Execution) {
        self.unbind_names_in_expr(&match_stmt.subject);
        let before = self.env.clone();
        let mut merged = before.clone();
        for case in &match_stmt.cases {
            self.env = before.clone();
            Unbinder { env: &mut self.env }.visit_pattern(&case.pattern);
            self.walk(&case.body, when.conditional());
            merged.join(&self.env);
        }
        self.env = merged;
    }

    fn unbind_names_in_expr(&mut self, expr: &'ast ast::Expr) {
        Unbinder { env: &mut self.env }.visit_expr(expr);
    }

    fn assign(&mut self, target: &'ast ast::Expr, value: &'ast ast::Expr, when: Execution) {
        match target {
            ast::Expr::Name(name) => {
                let is_library_attribute = value.as_attribute_expr().is_some_and(|attr| {
                    ATTRIBUTE_STEPS
                        .iter()
                        .any(|(_, step, _)| *step == attr.attr.as_str())
                });
                let refs = if is_library_attribute {
                    self.library_refs(value)
                } else {
                    self.env.resolve(value)
                };
                self.env.bind(name.id.as_str(), refs);
            }
            ast::Expr::Attribute(attr) => {
                let (owner, effect) = match attr.attr.as_str() {
                    "default" => (PLOTLY_TEMPLATES, Effect::GlobalTemplate),
                    "template" => (EXPRESS_DEFAULTS, Effect::ExpressTemplate),
                    "options" | "set_option" | "reset_option" => {
                        (PANDAS, Effect::PandasOptionsOverwritten)
                    }
                    "plotting" => (PANDAS_OPTIONS, Effect::PandasOptionsOverwritten),
                    "backend" => (PANDAS_PLOTTING, Effect::PandasBackend(backend_of(value))),
                    _ => return,
                };
                let base = self.library_refs(&attr.value);
                self.push_effect(base, owner, effect, when);
            }
            _ => self.unbind_names_in_expr(target),
        }
    }

    /// Records `effect` when `refs` may be `owner`, downgrading it when `refs` may be another object.
    fn push_effect(&mut self, refs: Refs, owner: Refs, effect: Effect, when: Execution) {
        if refs & owner != 0 {
            let when = if refs == owner {
                when
            } else {
                when.conditional()
            };
            self.push(when, Action::Set(effect));
        }
    }

    fn walk_option_call(&mut self, call: &'ast ast::ExprCall, when: Execution) {
        // Any other imported callee is not an option function, so it needs no type inference.
        let callee = match call.func.as_ref() {
            ast::Expr::Attribute(attr)
                if matches!(attr.attr.as_str(), "set_option" | "reset_option") =>
            {
                self.library_refs(&call.func)
            }
            callee => self.env.resolve(callee),
        };
        if callee & (PANDAS_SET_OPTION | PANDAS_RESET_OPTION) == 0 {
            return;
        }
        if let Some(value) = option_call_backend(call, callee & PANDAS_RESET_OPTION != 0) {
            let owner = callee & (PANDAS_SET_OPTION | PANDAS_RESET_OPTION);
            self.push_effect(callee, owner, Effect::PandasBackend(value), when);
        }
    }

    fn is_tracked_library(&self, module: &str) -> bool {
        match module.split('.').next() {
            Some("plotly") => self.plotly_is_library,
            Some("pandas") => self.pandas_is_library,
            _ => false,
        }
    }

    fn walk_import(&mut self, import: &'ast ast::StmtImport, when: Execution) {
        for alias in &import.names {
            let module = alias.name.as_str();
            let root = module.split('.').next().unwrap_or(module);
            let tracked = self.is_tracked_library(module);
            let (local, bound) = match &alias.asname {
                Some(local) => (local.as_str(), module),
                None => (root, root),
            };
            let refs = if tracked {
                module_refs(bound)
            } else {
                IMPORTED
            };
            self.env.bind(local, refs);
            if !tracked {
                self.push(
                    when,
                    Action::Import(ImportTarget {
                        module: Some(module.to_string()),
                        level: 0,
                        required: false,
                    }),
                );
            }
        }
    }

    fn walk_import_from(&mut self, import: &'ast ast::StmtImportFrom, when: Execution) {
        let module = import.module.as_ref().map(ast::Identifier::as_str);
        let tracked_base = module
            .filter(|module| import.level == 0 && self.is_tracked_library(module))
            .map(module_refs);
        if tracked_base.is_none() {
            self.push(
                when,
                Action::Import(ImportTarget {
                    module: module.map(str::to_string),
                    level: import.level,
                    required: true,
                }),
            );
        }
        for alias in &import.names {
            let name = alias.name.as_str();
            if name == "*" {
                // A star import can rebind any name that is visible so far.
                for refs in self.env.names.values_mut() {
                    *refs |= OTHER;
                }
                self.env.unbound = IMPORTED;
                continue;
            }
            let local = alias.asname.as_ref().map_or(name, ast::Identifier::as_str);
            let refs = tracked_base.map_or(IMPORTED, |base| attribute_refs(base, name));
            self.env.bind(local, refs);
            if tracked_base.is_none() {
                // `name` may be an ordinary symbol instead of a submodule, so it is optional.
                let candidate =
                    module.map_or_else(|| name.to_string(), |base| format!("{base}.{name}"));
                self.push(
                    when,
                    Action::Import(ImportTarget {
                        module: Some(candidate),
                        level: import.level,
                        required: false,
                    }),
                );
            }
        }
    }
}

fn backend_of(value: &ast::Expr) -> PandasPlottingBackend {
    match value {
        ast::Expr::StringLiteral(literal) if literal.value.to_str() == "plotly" => {
            PandasPlottingBackend::Plotly
        }
        ast::Expr::StringLiteral(_) => PandasPlottingBackend::Other,
        _ => PandasPlottingBackend::Unknown,
    }
}

/// Whether pandas reads an option name as more than plain text. Which options such a pattern
/// matches stays unknown. The `.` in every option name matches itself.
fn is_regex(pattern: &str) -> bool {
    pattern.contains(['\\', '^', '$', '*', '+', '?', '|', '(', '[', '{'])
}

/// Returns the backend that `pd.set_option(...)` or `pd.reset_option(...)` selects, or `None` when
/// the call names only other options. pandas matches option names case-insensitively, accepts a
/// unique part of a name, several name/value pairs, and a dict.
pub(crate) fn option_call_backend(
    call: &ast::ExprCall,
    is_reset: bool,
) -> Option<PandasPlottingBackend> {
    let arguments = &call.arguments;
    let names_backend = |pattern: &ast::Expr| match pattern {
        ast::Expr::StringLiteral(literal) => {
            let pattern = literal.value.to_str().to_ascii_lowercase();
            "plotting.backend".contains(&pattern) || is_regex(&pattern)
        }
        _ => true,
    };
    let is_exact = |pattern: &ast::Expr| matches!(pattern, ast::Expr::StringLiteral(s) if !is_regex(s.value.to_str()));
    if has_star_or_kw_spread(arguments) {
        return Some(PandasPlottingBackend::Unknown);
    }
    if is_reset {
        let pattern = arguments.find_argument_value("pat", 0)?;
        let resets = names_backend(pattern)
            || matches!(pattern, ast::Expr::StringLiteral(s) if s.value.to_str() == "all");
        return resets.then_some(if is_exact(pattern) {
            PandasPlottingBackend::Other
        } else {
            PandasPlottingBackend::Unknown
        });
    }

    let mut pairs: Vec<(&ast::Expr, &ast::Expr)> = Vec::new();
    match arguments.args.first() {
        Some(ast::Expr::Dict(dict)) => {
            for item in &dict.items {
                let Some(key) = &item.key else {
                    return Some(PandasPlottingBackend::Unknown);
                };
                pairs.push((key, &item.value));
            }
        }
        Some(_) if arguments.args.len() > 1 => {
            pairs.extend(
                arguments
                    .args
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|[k, v]| (k, v)),
            );
        }
        _ => {
            let pattern = arguments.find_argument_value("pat", 0)?;
            let Some(value) = arguments
                .find_keyword("val")
                .or_else(|| arguments.find_keyword("value"))
            else {
                return names_backend(pattern).then_some(PandasPlottingBackend::Unknown);
            };
            pairs.push((pattern, &value.value));
        }
    }
    pairs
        .into_iter()
        .rfind(|(pattern, _)| names_backend(pattern))
        .map(|(pattern, value)| {
            if is_exact(pattern) {
                backend_of(value)
            } else {
                PandasPlottingBackend::Unknown
            }
        })
}

/// Marks every name that an expression, pattern or simple statement binds or deletes as unknown.
struct Unbinder<'env, 'ast> {
    env: &'env mut AliasEnv<'ast>,
}

impl<'ast> Visitor<'ast> for Unbinder<'_, 'ast> {
    fn visit_expr(&mut self, expr: &'ast ast::Expr) {
        match expr {
            ast::Expr::Name(name) if !name.ctx.is_load() => {
                self.env.bind(name.id.as_str(), OTHER);
            }
            ast::Expr::Lambda(_) => {}
            _ => walk_expr(self, expr),
        }
    }

    fn visit_comprehension(&mut self, comprehension: &'ast ast::Comprehension) {
        // The target belongs to the comprehension's own scope.
        self.visit_expr(&comprehension.iter);
        for condition in &comprehension.ifs {
            self.visit_expr(condition);
        }
    }

    fn visit_pattern(&mut self, pattern: &'ast ast::Pattern) {
        let captured = match pattern {
            ast::Pattern::MatchAs(p) => p.name.as_ref(),
            ast::Pattern::MatchStar(p) => p.name.as_ref(),
            ast::Pattern::MatchMapping(p) => p.rest(),
            _ => None,
        };
        if let Some(name) = captured {
            self.env.bind(name.as_str(), OTHER);
        }
        walk_pattern(self, pattern);
    }
}
