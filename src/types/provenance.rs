use std::collections::{BTreeSet, VecDeque};

use ruff_db::files::File;
use ruff_db::parsed::{ParsedModuleRef, parsed_module};
use ruff_db::source::source_text;
use ruff_python_ast as ast;
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_pattern, walk_stmt};
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::{FxHashMap, FxHashSet};
use ty_module_resolver::{Module, ModuleName, SearchPath, file_to_module, resolve_real_module};
use ty_python_core::ProgramFile;
use ty_python_core::definition::DefinitionKind;
use ty_python_semantic::Db as SemanticDb;

use crate::types::db::XpxDb;
use crate::types::provider::{
    ProbeId, TyTypeProvider, TypeEvidence, TypeProvider, TypeUncertainty,
    same_file_definition_value,
};

const MAX_CALLER_DEPTH: usize = 6;
const MAX_CALLER_VISITS: usize = 64;
const MAX_IMPORT_MODULES: usize = 512;

/// Whether [`collect_imported_side_effects`] finished walking all reachable first-party imports.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ImportWalkStatus {
    #[default]
    Complete,
    /// Traversal stopped early or could not inspect a reachable import due to module cap,
    /// unreadable file, syntax error, unresolved relative import, or class-body import.
    Incomplete,
}

/// Side effects discovered across executable transitive first-party imports and ancestor
/// package `__init__.py` modules via `ty_module_resolver::resolve_real_module`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ImportedSideEffects {
    /// `plotly.io.templates.default = ...` (applies to both `px` and `go.Figure`).
    pub plotly_global_template: bool,
    /// `plotly.express.defaults.template = ...` (applies ONLY to `px`, NOT `go.Figure`).
    pub plotly_express_template: bool,
    /// `pandas.options.plotting.backend = ...` or `pd.set_option("plotting.backend", ...)`.
    pub pandas_plotting_backend: bool,
    /// Sorted list of visited runtime module names (for deterministic testing & evidence).
    pub visited_modules: Vec<String>,
    /// Whether the import walk completed or was truncated/blocked by errors.
    pub status: ImportWalkStatus,
}

struct ImportTarget {
    module: Option<String>,
    level: u32,
    required: bool,
}

#[derive(Default)]
struct ModuleAliases {
    pio: BTreeSet<String>,
    px: BTreeSet<String>,
    plotly: BTreeSet<String>,
    pio_templates: BTreeSet<String>,
    px_defaults: BTreeSet<String>,
    pd: BTreeSet<String>,
}

/// Iteratively walks executable first-party imports and enclosing package `__init__.py` files
/// using `ty_module_resolver::resolve_real_module` (NOT typing-mode `resolve_module`).
///
/// Restricts traversal strictly to first-party modules (skipping third-party `site-packages`,
/// stubs, and vendored stdlib), clears parsed ASTs on drop (`load_then_clear_on_drop`), and
/// caps total visited modules (`MAX_IMPORT_MODULES`).
pub fn collect_imported_side_effects(
    db: &XpxDb,
    program_file: ProgramFile<'_>,
) -> ImportedSideEffects {
    let mut effects = ImportedSideEffects::default();
    let mut visited_files: FxHashSet<File> = FxHashSet::default();
    let mut visited_modules: BTreeSet<String> = BTreeSet::new();
    let mut worklist: VecDeque<File> = VecDeque::new();

    let entry_file = program_file.file(db);
    enqueue_ancestor_packages(db, program_file, &mut worklist, &visited_files);
    worklist.push_back(entry_file);

    while let Some(file) = worklist.pop_front() {
        if file.is_stub(db) || file.path(db).is_vendored_path() || visited_files.contains(&file) {
            continue;
        }
        if visited_files.len() >= MAX_IMPORT_MODULES {
            effects.status = ImportWalkStatus::Incomplete;
            break;
        }
        visited_files.insert(file);

        let current_pf = db.program_file(file);
        if let Some(module) = file_to_module(db, current_pf.resolver_file(db)) {
            visited_modules.insert(module.name(db).as_str().to_string());
        }

        let source = source_text(db, file);
        if source.read_error().is_some() {
            effects.status = ImportWalkStatus::Incomplete;
            continue;
        }
        // Preserve the active entry file's AST in Salsa (single-parse invariant), while clearing
        // disposable transitively imported ASTs on drop to bound peak RSS.
        let parsed_handle = parsed_module(db, current_pf.python_file(db));
        let parsed = if file == entry_file {
            crate::types::db::ParsedHandle::Retained(parsed_handle.load(db))
        } else {
            crate::types::db::ParsedHandle::Guarded(parsed_handle.load_then_clear_on_drop(db))
        };
        let parsed_ref = parsed.as_ref();
        if !parsed_ref.errors().is_empty() {
            effects.status = ImportWalkStatus::Incomplete;
            continue;
        }

        let mut aliases = ModuleAliases::default();
        let mut import_targets: Vec<ImportTarget> = Vec::new();
        collect_stmts_imports_and_effects(
            &parsed_ref.syntax().body,
            &mut aliases,
            &mut import_targets,
            &mut effects,
        );

        let importing_file = current_pf.as_importing_file(db);
        for target in import_targets {
            let Ok(mod_name) = ModuleName::from_identifier_parts(
                db,
                importing_file,
                target.module.as_deref(),
                target.level,
            ) else {
                if target.level > 0 && target.required {
                    effects.status = ImportWalkStatus::Incomplete;
                }
                continue;
            };
            let Some(resolved) = resolve_real_module(db, importing_file, &mod_name) else {
                if target.level > 0 && target.required {
                    effects.status = ImportWalkStatus::Incomplete;
                }
                continue;
            };
            if !is_first_party_runtime_module(db, resolved) {
                continue;
            }
            let Some(target_file) = resolved.file(db) else {
                continue;
            };
            if !visited_files.contains(&target_file) {
                enqueue_ancestor_packages(
                    db,
                    db.program_file(target_file),
                    &mut worklist,
                    &visited_files,
                );
                worklist.push_back(target_file);
            }
        }
    }

    effects.visited_modules = visited_modules.into_iter().collect();
    effects
}

fn is_first_party_runtime_module(db: &XpxDb, module: Module<'_>) -> bool {
    let Some(file) = module.file(db) else {
        return false;
    };
    if file.is_stub(db) || file.path(db).is_vendored_path() {
        return false;
    }
    module
        .search_path(db)
        .is_some_and(SearchPath::is_first_party)
}

fn enqueue_ancestor_packages(
    db: &XpxDb,
    program_file: ProgramFile<'_>,
    worklist: &mut VecDeque<File>,
    visited_files: &FxHashSet<File>,
) {
    let Some(current_module) = file_to_module(db, program_file.resolver_file(db)) else {
        return;
    };
    let mut ancestors = Vec::new();
    let mut parent_opt = current_module.name(db).parent();
    while let Some(parent) = parent_opt {
        ancestors.push(parent.clone());
        parent_opt = parent.parent();
    }
    let importing = program_file.as_importing_file(db);
    for parent in ancestors.into_iter().rev() {
        if let Some(pkg_mod) = resolve_real_module(db, importing, &parent)
            && is_first_party_runtime_module(db, pkg_mod)
            && let Some(pkg_file) = pkg_mod.file(db)
            && !visited_files.contains(&pkg_file)
        {
            worklist.push_back(pkg_file);
        }
    }
}

fn collect_stmts_imports_and_effects(
    stmts: &[ast::Stmt],
    aliases: &mut ModuleAliases,
    import_targets: &mut Vec<ImportTarget>,
    effects: &mut ImportedSideEffects,
) {
    for stmt in stmts {
        match stmt {
            ast::Stmt::Import(imp) => record_import_stmt(imp, aliases, import_targets),
            ast::Stmt::ImportFrom(imp) => record_import_from_stmt(imp, aliases, import_targets),
            ast::Stmt::Assign(assign) => {
                for target in &assign.targets {
                    if let Some(parts) = attr_chain(target) {
                        classify_attr_assignment(&parts, aliases, effects);
                    }
                }
            }
            ast::Stmt::Expr(expr_stmt) => {
                if let ast::Expr::Call(call) = expr_stmt.value.as_ref()
                    && let Some(parts) = attr_chain(&call.func)
                    && parts.len() == 2
                    && aliases.pd.contains(parts[0])
                    && parts[1] == "set_option"
                    && let Some(ast::Expr::StringLiteral(lit)) = call.arguments.find_positional(0)
                    && lit.value.to_str() == "plotting.backend"
                {
                    effects.pandas_plotting_backend = true;
                }
            }
            ast::Stmt::If(if_stmt) => {
                if !is_type_checking_guard(&if_stmt.test) {
                    collect_stmts_imports_and_effects(
                        &if_stmt.body,
                        aliases,
                        import_targets,
                        effects,
                    );
                }
                for clause in &if_stmt.elif_else_clauses {
                    if !clause.test.as_ref().is_some_and(is_type_checking_guard) {
                        collect_stmts_imports_and_effects(
                            &clause.body,
                            aliases,
                            import_targets,
                            effects,
                        );
                    }
                }
            }
            ast::Stmt::Try(try_stmt) => {
                collect_stmts_imports_and_effects(&try_stmt.body, aliases, import_targets, effects);
                for handler in &try_stmt.handlers {
                    let ast::ExceptHandler::ExceptHandler(h) = handler;
                    collect_stmts_imports_and_effects(&h.body, aliases, import_targets, effects);
                }
                collect_stmts_imports_and_effects(
                    &try_stmt.orelse,
                    aliases,
                    import_targets,
                    effects,
                );
                collect_stmts_imports_and_effects(
                    &try_stmt.finalbody,
                    aliases,
                    import_targets,
                    effects,
                );
            }
            ast::Stmt::With(with_stmt) => {
                collect_stmts_imports_and_effects(
                    &with_stmt.body,
                    aliases,
                    import_targets,
                    effects,
                );
            }
            ast::Stmt::For(for_stmt) => {
                collect_stmts_imports_and_effects(&for_stmt.body, aliases, import_targets, effects);
                collect_stmts_imports_and_effects(
                    &for_stmt.orelse,
                    aliases,
                    import_targets,
                    effects,
                );
            }
            ast::Stmt::While(while_stmt) => {
                collect_stmts_imports_and_effects(
                    &while_stmt.body,
                    aliases,
                    import_targets,
                    effects,
                );
                collect_stmts_imports_and_effects(
                    &while_stmt.orelse,
                    aliases,
                    import_targets,
                    effects,
                );
            }
            ast::Stmt::Match(match_stmt) => {
                for case in &match_stmt.cases {
                    collect_stmts_imports_and_effects(&case.body, aliases, import_targets, effects);
                }
            }
            ast::Stmt::ClassDef(class_stmt) if stmts_contain_import(&class_stmt.body) => {
                effects.status = ImportWalkStatus::Incomplete;
            }
            _ => {}
        }
    }
}

fn stmts_contain_import(stmts: &[ast::Stmt]) -> bool {
    struct ImportFinder(bool);
    impl<'ast> Visitor<'ast> for ImportFinder {
        fn visit_stmt(&mut self, stmt: &'ast ast::Stmt) {
            if self.0 {
                return;
            }
            match stmt {
                ast::Stmt::Import(_) | ast::Stmt::ImportFrom(_) => {
                    self.0 = true;
                }
                ast::Stmt::FunctionDef(_) => {}
                _ => walk_stmt(self, stmt),
            }
        }
    }
    let mut finder = ImportFinder(false);
    for stmt in stmts {
        finder.visit_stmt(stmt);
        if finder.0 {
            return true;
        }
    }
    false
}

fn is_type_checking_guard(test: &ast::Expr) -> bool {
    match test {
        ast::Expr::Name(name) => name.id.as_str() == "TYPE_CHECKING",
        ast::Expr::Attribute(attr) => attr.attr.as_str() == "TYPE_CHECKING",
        _ => false,
    }
}

fn record_import_stmt(
    imp: &ast::StmtImport,
    aliases: &mut ModuleAliases,
    import_targets: &mut Vec<ImportTarget>,
) {
    for alias in &imp.names {
        let target = alias.name.as_str();
        match (target, alias.asname.as_ref()) {
            ("plotly.io", Some(local)) => {
                aliases.pio.insert(local.as_str().to_string());
            }
            ("plotly.io" | "plotly.express" | "plotly", None) => {
                // `import plotly.io` binds `plotly` in scope, enabling `plotly.io.templates.default`.
                aliases.plotly.insert("plotly".to_string());
            }
            ("plotly.express", Some(local)) => {
                aliases.px.insert(local.as_str().to_string());
            }
            ("plotly", Some(local)) => {
                aliases.plotly.insert(local.as_str().to_string());
            }
            ("pandas", asname) => {
                let local = asname.map_or("pandas", |a| a.as_str());
                aliases.pd.insert(local.to_string());
            }
            _ => {
                import_targets.push(ImportTarget {
                    module: Some(target.to_string()),
                    level: 0,
                    required: false,
                });
            }
        }
    }
}

fn record_import_from_stmt(
    imp: &ast::StmtImportFrom,
    aliases: &mut ModuleAliases,
    import_targets: &mut Vec<ImportTarget>,
) {
    let module_str = imp.module.as_ref().map(|m| m.as_str().to_string());
    match module_str.as_deref() {
        Some("plotly") if imp.level == 0 => {
            for alias in &imp.names {
                let local = alias
                    .asname
                    .as_ref()
                    .map_or(alias.name.as_str(), |a| a.as_str());
                if alias.name.as_str() == "io" {
                    aliases.pio.insert(local.to_string());
                } else if alias.name.as_str() == "express" {
                    aliases.px.insert(local.to_string());
                }
            }
        }
        Some("plotly.io") if imp.level == 0 => {
            for alias in &imp.names {
                if alias.name.as_str() == "templates" {
                    let local = alias.asname.as_ref().map_or("templates", |a| a.as_str());
                    aliases.pio_templates.insert(local.to_string());
                }
            }
        }
        Some("plotly.express") if imp.level == 0 => {
            for alias in &imp.names {
                if alias.name.as_str() == "defaults" {
                    let local = alias.asname.as_ref().map_or("defaults", |a| a.as_str());
                    aliases.px_defaults.insert(local.to_string());
                }
            }
        }
        _ => {
            if module_str.is_some() || imp.level > 0 {
                import_targets.push(ImportTarget {
                    module: module_str.clone(),
                    level: imp.level,
                    required: true,
                });
            }
            // Speculatively queue candidate submodules for `from . import theme` and
            // `from pkg import theme`; these are optional because `alias.name` may be an
            // ordinary symbol rather than a submodule.
            for alias in &imp.names {
                if alias.name.as_str() == "*" {
                    continue;
                }
                let candidate = match &module_str {
                    Some(base) => format!("{base}.{}", alias.name.as_str()),
                    None => alias.name.as_str().to_string(),
                };
                import_targets.push(ImportTarget {
                    module: Some(candidate),
                    level: imp.level,
                    required: false,
                });
            }
        }
    }
}

fn classify_attr_assignment(
    parts: &[&str],
    aliases: &ModuleAliases,
    effects: &mut ImportedSideEffects,
) {
    match parts {
        [root, "default"] if aliases.pio_templates.contains(*root) => {
            effects.plotly_global_template = true;
        }
        [root, "template"] if aliases.px_defaults.contains(*root) => {
            effects.plotly_express_template = true;
        }
        [root, "templates", "default"] if aliases.pio.contains(*root) => {
            effects.plotly_global_template = true;
        }
        [root, "io", "templates", "default"] if aliases.plotly.contains(*root) => {
            effects.plotly_global_template = true;
        }
        [root, "defaults", "template"] if aliases.px.contains(*root) => {
            effects.plotly_express_template = true;
        }
        [root, "express", "defaults", "template"] if aliases.plotly.contains(*root) => {
            effects.plotly_express_template = true;
        }
        [root, "options", "plotting", "backend"] if aliases.pd.contains(*root) => {
            effects.pandas_plotting_backend = true;
        }
        _ => {}
    }
}

fn attr_chain(expr: &ast::Expr) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    let mut current = expr;
    while let ast::Expr::Attribute(attr) = current {
        parts.push(attr.attr.as_str());
        current = &attr.value;
    }
    let ast::Expr::Name(name) = current else {
        return None;
    };
    parts.push(name.id.as_str());
    parts.reverse();
    Some(parts)
}

/// Result of bounded intra-file caller-argument propagation for an unannotated parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallerArgProvenance {
    pub proven: bool,
    pub uncertainty: TypeUncertainty,
    pub caller_count: usize,
    pub reason: Option<String>,
}

/// Checks whether an unannotated parameter load `param_use` inside `func` is provably backed by
/// expressions satisfying `predicate` across all direct intra-file callers (following
/// `outer -> inner` chains), while rejecting mixed callers, decorated/wrapped functions,
/// escaped/passed references (`handed_on`), `*args`/`**kwargs` (`spread`), default-fallback
/// omissions, rebound parameters, uncalled functions, duplicate top-level defs, shadowed callees,
/// and class methods.
pub fn prove_parameter_via_callers<'ast, P>(
    module: &'ast ast::ModModule,
    provider: &TyTypeProvider<'_>,
    func: &'ast ast::StmtFunctionDef,
    param_use: &'ast ast::ExprName,
    mut predicate: P,
) -> CallerArgProvenance
where
    P: FnMut(&'ast ast::Expr) -> bool,
{
    let index = ModuleCallIndex::build(module);
    let mut traversal = CallerTraversal {
        index: &index,
        provider,
        visited_fns: FxHashSet::default(),
        visits: 0,
        out: Vec::new(),
    };

    if let Err(reason) = traversal.collect(func, param_use, 0) {
        return CallerArgProvenance {
            proven: false,
            uncertainty: TypeUncertainty::Unresolved,
            caller_count: 0,
            reason: Some(reason),
        };
    }

    let resolved_args = traversal.out;
    if resolved_args.is_empty() {
        return CallerArgProvenance {
            proven: false,
            uncertainty: TypeUncertainty::Unresolved,
            caller_count: 0,
            reason: Some("no direct callers found".to_string()),
        };
    }

    let mut matched = 0usize;
    for arg in &resolved_args {
        if predicate(arg) {
            matched += 1;
        }
    }

    if matched == resolved_args.len() {
        CallerArgProvenance {
            proven: true,
            uncertainty: TypeUncertainty::None,
            caller_count: resolved_args.len(),
            reason: None,
        }
    } else if matched > 0 {
        CallerArgProvenance {
            proven: false,
            uncertainty: TypeUncertainty::MixedUnion,
            caller_count: resolved_args.len(),
            reason: Some("mixed callers: not all call arguments satisfy predicate".to_string()),
        }
    } else {
        CallerArgProvenance {
            proven: false,
            uncertainty: TypeUncertainty::None,
            caller_count: resolved_args.len(),
            reason: Some("no caller argument satisfied predicate".to_string()),
        }
    }
}

/// Convenience helper checking whether `expr` matches `probe` directly via `ty` OR (strictly for
/// an **unannotated** function parameter whose inferred type is `Dynamic`/`Unresolved`) via bounded
/// intra-file caller-argument propagation. Never overrides explicit type annotations.
pub fn expr_matches_probe_with_caller_propagation<'ast>(
    module: &'ast ast::ModModule,
    provider: &TyTypeProvider<'_>,
    enclosing_func: Option<&'ast ast::StmtFunctionDef>,
    expr: &'ast ast::Expr,
    probe: ProbeId,
) -> TypeEvidence {
    let direct = provider.matches_probe(expr, probe);
    if direct.matched {
        return direct;
    }
    if !matches!(
        direct.uncertainty,
        TypeUncertainty::Dynamic | TypeUncertainty::Unresolved
    ) {
        return direct;
    }
    let Some(func) = enclosing_func else {
        return direct;
    };
    let ast::Expr::Name(name) = expr else {
        return direct;
    };
    // Never override an explicit parameter annotation (e.g., `def f(fig: Drawing): ...`).
    if parameter_has_annotation(&func.parameters, name.id.as_str()) {
        return direct;
    }
    let caller_res = prove_parameter_via_callers(module, provider, func, name, |arg| {
        provider.matches_probe(arg, probe).matched
    });
    if caller_res.proven {
        TypeEvidence::matched_with(
            Vec::new(),
            direct.display_summary,
            Some(format!(
                "proven via {} intra-file caller(s)",
                caller_res.caller_count
            )),
        )
    } else {
        direct
    }
}

fn parameter_has_annotation(params: &ast::Parameters, name: &str) -> bool {
    params
        .posonlyargs
        .iter()
        .chain(params.args.iter())
        .chain(params.kwonlyargs.iter())
        .any(|p| p.parameter.name.as_str() == name && p.parameter.annotation.is_some())
}

struct CallerTraversal<'a, 'db, 'ast> {
    index: &'a ModuleCallIndex<'ast>,
    provider: &'a TyTypeProvider<'db>,
    visited_fns: FxHashSet<&'ast str>,
    visits: usize,
    out: Vec<&'ast ast::Expr>,
}

impl<'ast> CallerTraversal<'_, '_, 'ast> {
    fn collect(
        &mut self,
        func: &'ast ast::StmtFunctionDef,
        param_use: &'ast ast::ExprName,
        depth: usize,
    ) -> std::result::Result<(), String> {
        if depth >= MAX_CALLER_DEPTH {
            return Err("caller chain exceeded max depth".to_string());
        }
        self.visits += 1;
        if self.visits > MAX_CALLER_VISITS {
            return Err("caller traversal exceeded visit budget".to_string());
        }

        let fn_name = func.name.as_str();
        if !self.visited_fns.insert(fn_name) {
            return Err("recursive caller cycle".to_string());
        }

        // Verify `func` is THE unique top-level function definition (by AST pointer identity,
        // rejecting class methods with the same name as a top-level function and duplicate defs).
        let Some(&indexed_fn) = self.index.top_level_functions.get(fn_name) else {
            return Err("function is not a unique top-level function".to_string());
        };
        if !std::ptr::eq(indexed_fn, func) {
            return Err(
                "function is not the top-level definition (e.g., class method)".to_string(),
            );
        }
        if !func.decorator_list.is_empty() {
            return Err("function is decorated".to_string());
        }
        if self.index.escaped_names.contains(fn_name) {
            return Err("function reference escapes as a value".to_string());
        }

        // Verify the reaching definition of `param_use` is ONLY the function parameter itself
        // (rejects rebound parameters like `fig = Drawing()`).
        let Some((defs, all_bindings, crosses_scope)) =
            self.provider.raw_reaching_definitions(param_use)
        else {
            return Err("no reaching definitions for parameter".to_string());
        };
        if !all_bindings || crosses_scope || defs.len() != 1 {
            return Err("parameter has ambiguous or rebound definitions".to_string());
        }
        if !matches!(
            defs[0].kind(self.provider.db()),
            DefinitionKind::Parameter(_)
        ) {
            return Err("binding is not a parameter".to_string());
        }
        // Confirm the parameter definition actually belongs to `func`'s own parameter list.
        let param_def_parsed =
            parsed_module(self.provider.db(), defs[0].python_file(self.provider.db()))
                .load(self.provider.db());
        let param_def_range = defs[0]
            .full_range(self.provider.db(), &param_def_parsed)
            .range();
        if !func.parameters.range().contains_range(param_def_range) {
            return Err("parameter definition does not belong to enclosing function".to_string());
        }

        let param_name = param_use.id.as_str();
        let Some(param_slot) = find_param_slot(&func.parameters, param_name) else {
            return Err("parameter not found in signature".to_string());
        };

        let Some(calls) = self.index.direct_calls.get(fn_name) else {
            return Err("function has no direct callers".to_string());
        };

        let mut matched_call = false;
        for call_site in calls {
            // Only skip calls proven to resolve EXCLUSIVELY to a different binding; fail closed
            // on any ambiguous call (conditional import, conditional rebind, global rebind) that
            // could reach `func`.
            match classify_callee(self.provider, call_site.callee, func) {
                CalleeMatch::Exact => {}
                CalleeMatch::DefinitelyOther => continue,
                CalleeMatch::Ambiguous => {
                    return Err("ambiguous callee resolution may reach function".to_string());
                }
            }
            matched_call = true;

            if has_star_or_kw_spread(&call_site.call.arguments) {
                return Err("call uses *args or **kwargs spread".to_string());
            }
            let Some(arg_expr) = extract_argument_for_slot(&call_site.call.arguments, param_slot)
            else {
                return Err("call omits parameter (uses default)".to_string());
            };

            // If the argument is an unannotated bare parameter of the caller function, recurse.
            if let ast::Expr::Name(arg_name) = arg_expr
                && let Some(caller_func) = call_site.enclosing_func
                && !parameter_has_annotation(&caller_func.parameters, arg_name.id.as_str())
                && find_param_slot(&caller_func.parameters, arg_name.id.as_str()).is_some()
            {
                self.collect(caller_func, arg_name, depth + 1)?;
            } else {
                self.out.push(arg_expr);
            }
        }

        self.visited_fns.remove(fn_name);
        if !matched_call {
            return Err("no resolved direct callers found".to_string());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CalleeMatch {
    Exact,
    DefinitelyOther,
    Ambiguous,
}

fn classify_callee(
    provider: &TyTypeProvider<'_>,
    callee: &ast::ExprName,
    func: &ast::StmtFunctionDef,
) -> CalleeMatch {
    let Some(res) = provider.reaching_definitions(callee) else {
        return CalleeMatch::Ambiguous;
    };
    let target_file = provider.program_file().file(provider.db());
    if !res.is_complete() || res.crosses_scope_declaration {
        return CalleeMatch::Ambiguous;
    }
    let matches_func = |site: &crate::types::provider::ReachingDefSite| {
        site.file == target_file && site.range == func.range()
    };
    if res.definitions.len() == 1 && matches_func(&res.definitions[0]) {
        CalleeMatch::Exact
    } else if res.definitions.iter().any(matches_func) {
        CalleeMatch::Ambiguous
    } else {
        CalleeMatch::DefinitelyOther
    }
}

#[derive(Debug, Clone, Copy)]
enum ParamSlot<'a> {
    PositionalOnly { index: usize },
    PositionalOrKeyword { index: usize, name: &'a str },
    KeywordOnly { name: &'a str },
}

fn find_param_slot<'a>(params: &'a ast::Parameters, name: &str) -> Option<ParamSlot<'a>> {
    for (idx, param) in params.posonlyargs.iter().enumerate() {
        if param.parameter.name.as_str() == name {
            return Some(ParamSlot::PositionalOnly { index: idx });
        }
    }
    let offset = params.posonlyargs.len();
    for (idx, param) in params.args.iter().enumerate() {
        if param.parameter.name.as_str() == name {
            return Some(ParamSlot::PositionalOrKeyword {
                index: offset + idx,
                name: param.parameter.name.as_str(),
            });
        }
    }
    for param in &params.kwonlyargs {
        if param.parameter.name.as_str() == name {
            return Some(ParamSlot::KeywordOnly {
                name: param.parameter.name.as_str(),
            });
        }
    }
    None
}

fn has_star_or_kw_spread(args: &ast::Arguments) -> bool {
    args.args
        .iter()
        .any(|arg| matches!(arg, ast::Expr::Starred(_)))
        || args.keywords.iter().any(|kw| kw.arg.is_none())
}

fn extract_argument_for_slot<'ast>(
    args: &'ast ast::Arguments,
    slot: ParamSlot<'_>,
) -> Option<&'ast ast::Expr> {
    match slot {
        ParamSlot::PositionalOnly { index } => args.find_positional(index),
        ParamSlot::PositionalOrKeyword { index, name } => args.find_argument_value(name, index),
        ParamSlot::KeywordOnly { name } => args.find_keyword(name).map(|kw| &kw.value),
    }
}

struct CallSite<'ast> {
    callee: &'ast ast::ExprName,
    call: &'ast ast::ExprCall,
    enclosing_func: Option<&'ast ast::StmtFunctionDef>,
}

struct ModuleCallIndex<'ast> {
    top_level_functions: FxHashMap<&'ast str, &'ast ast::StmtFunctionDef>,
    direct_calls: FxHashMap<&'ast str, Vec<CallSite<'ast>>>,
    escaped_names: FxHashSet<&'ast str>,
}

impl<'ast> ModuleCallIndex<'ast> {
    fn build(module: &'ast ast::ModModule) -> Self {
        let mut top_level_functions = FxHashMap::default();
        let mut duplicate_names: FxHashSet<&'ast str> = FxHashSet::default();
        for stmt in &module.body {
            if let ast::Stmt::FunctionDef(func) = stmt {
                let name = func.name.as_str();
                if top_level_functions.insert(name, func).is_some() {
                    duplicate_names.insert(name);
                }
            }
        }
        for dup in duplicate_names {
            top_level_functions.remove(dup);
        }

        let mut visitor = CallIndexVisitor {
            top_level_functions: &top_level_functions,
            direct_calls: FxHashMap::default(),
            escaped_names: FxHashSet::default(),
            current_func: None,
            class_depth: 0,
        };
        for stmt in &module.body {
            visitor.visit_stmt(stmt);
        }
        let CallIndexVisitor {
            direct_calls,
            escaped_names,
            ..
        } = visitor;
        Self {
            top_level_functions,
            direct_calls,
            escaped_names,
        }
    }
}

struct CallIndexVisitor<'a, 'ast> {
    top_level_functions: &'a FxHashMap<&'ast str, &'ast ast::StmtFunctionDef>,
    direct_calls: FxHashMap<&'ast str, Vec<CallSite<'ast>>>,
    escaped_names: FxHashSet<&'ast str>,
    current_func: Option<&'ast ast::StmtFunctionDef>,
    class_depth: usize,
}

impl<'ast> Visitor<'ast> for CallIndexVisitor<'_, 'ast> {
    fn visit_stmt(&mut self, stmt: &'ast ast::Stmt) {
        match stmt {
            ast::Stmt::FunctionDef(func) => {
                let prev = self.current_func;
                if self.class_depth == 0 {
                    self.current_func = Some(func);
                } else {
                    self.current_func = None;
                }
                walk_stmt(self, stmt);
                self.current_func = prev;
            }
            ast::Stmt::ClassDef(_) => {
                self.class_depth += 1;
                walk_stmt(self, stmt);
                self.class_depth -= 1;
            }
            _ => walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &'ast ast::Expr) {
        match expr {
            ast::Expr::Call(call) => {
                if let ast::Expr::Name(callee) = call.func.as_ref()
                    && self.top_level_functions.contains_key(callee.id.as_str())
                {
                    self.direct_calls
                        .entry(callee.id.as_str())
                        .or_default()
                        .push(CallSite {
                            callee,
                            call,
                            enclosing_func: self.current_func,
                        });
                    for arg in &call.arguments.args {
                        self.visit_expr(arg);
                    }
                    for kw in &call.arguments.keywords {
                        self.visit_expr(&kw.value);
                    }
                    return;
                }
                walk_expr(self, expr);
            }
            ast::Expr::Name(name) => {
                if name.ctx.is_load() && self.top_level_functions.contains_key(name.id.as_str()) {
                    self.escaped_names.insert(name.id.as_str());
                }
            }
            _ => walk_expr(self, expr),
        }
    }
}

/// Resolves a variable load to its unique same-file assignment value expression when
/// `reaching_definitions` identifies all bindings unambiguously (and without tuple unpacking).
pub fn unique_reaching_call<'ast>(
    provider: &TyTypeProvider<'_>,
    parsed: &'ast ParsedModuleRef,
    expr: &'ast ast::Expr,
) -> Option<&'ast ast::ExprCall> {
    match expr {
        ast::Expr::Call(call) => Some(call),
        ast::Expr::Name(name) => {
            let (defs, all_bindings, crosses_scope) = provider.raw_reaching_definitions(name)?;
            if !all_bindings || crosses_scope || defs.len() != 1 {
                return None;
            }
            let target_file = provider.program_file().file(provider.db());
            let val = same_file_definition_value(provider.db(), target_file, parsed, defs[0])?;
            val.as_call_expr()
        }
        _ => None,
    }
}

/// Checks whether the **latest** direct statement in `stmts` prior to `before_range` invoking
/// `var_name.<method>(...)` (without intervening rebinding, deletion, import, pattern capture,
/// walrus assignment, or nested/conditional `var_name.<method>` refit) satisfies `pred`.
///
/// Note: Phase 0 syntactic statement-level state tracker; Phase 2 rules should additionally verify
/// reaching-definition receiver identity before adopting stateful diagnostics.
pub fn has_prior_method_call<'ast, P>(
    stmts: &'ast [ast::Stmt],
    var_name: &str,
    method_name: &str,
    before_range: TextRange,
    mut pred: P,
) -> bool
where
    P: FnMut(&'ast ast::ExprCall) -> bool,
{
    let mut matched = false;
    for stmt in stmts {
        if stmt.range().start() >= before_range.start() {
            break;
        }
        if let Some(call) = direct_non_rebinding_method_call(stmt, var_name, method_name) {
            if call_args_touch_var(call, var_name, method_name) {
                matched = false;
            } else {
                matched = pred(call);
            }
            continue;
        }
        if stmt_touches_var_or_method(stmt, var_name, method_name) {
            matched = false;
        }
    }
    matched
}

fn direct_non_rebinding_method_call<'ast>(
    stmt: &'ast ast::Stmt,
    var_name: &str,
    method_name: &str,
) -> Option<&'ast ast::ExprCall> {
    let call = match stmt {
        ast::Stmt::Expr(expr_stmt) => expr_stmt.value.as_call_expr()?,
        ast::Stmt::Assign(assign)
            if !assign
                .targets
                .iter()
                .any(|t| expr_contains_store_name(t, var_name)) =>
        {
            assign.value.as_call_expr()?
        }
        ast::Stmt::AnnAssign(ann) if !expr_contains_store_name(&ann.target, var_name) => {
            ann.value.as_deref()?.as_call_expr()?
        }
        _ => return None,
    };
    let ast::Expr::Attribute(attr) = call.func.as_ref() else {
        return None;
    };
    if attr.attr.as_str() == method_name
        && matches!(attr.value.as_ref(), ast::Expr::Name(recv) if recv.id.as_str() == var_name)
    {
        Some(call)
    } else {
        None
    }
}

fn call_args_touch_var(call: &ast::ExprCall, var_name: &str, method_name: &str) -> bool {
    let mut visitor = TouchVisitor {
        var_name,
        method_name,
        touched: false,
    };
    for arg in &call.arguments.args {
        visitor.visit_expr(arg);
        if visitor.touched {
            return true;
        }
    }
    for kw in &call.arguments.keywords {
        visitor.visit_expr(&kw.value);
        if visitor.touched {
            return true;
        }
    }
    false
}

struct TouchVisitor<'a> {
    var_name: &'a str,
    method_name: &'a str,
    touched: bool,
}

impl<'ast> Visitor<'ast> for TouchVisitor<'_> {
    fn visit_stmt(&mut self, stmt: &'ast ast::Stmt) {
        if self.touched {
            return;
        }
        match stmt {
            ast::Stmt::FunctionDef(f) => {
                if f.name.as_str() == self.var_name {
                    self.touched = true;
                }
                return;
            }
            ast::Stmt::ClassDef(c) => {
                if c.name.as_str() == self.var_name {
                    self.touched = true;
                }
                return;
            }
            ast::Stmt::Assign(a)
                if a.targets
                    .iter()
                    .any(|t| expr_contains_store_name(t, self.var_name)) =>
            {
                self.touched = true;
                return;
            }
            ast::Stmt::AnnAssign(a) if expr_contains_store_name(&a.target, self.var_name) => {
                self.touched = true;
                return;
            }
            ast::Stmt::AugAssign(a) if expr_contains_store_name(&a.target, self.var_name) => {
                self.touched = true;
                return;
            }
            ast::Stmt::Delete(d)
                if d.targets
                    .iter()
                    .any(|t| matches!(t, ast::Expr::Name(n) if n.id.as_str() == self.var_name)) =>
            {
                self.touched = true;
                return;
            }
            ast::Stmt::For(f) if expr_contains_store_name(&f.target, self.var_name) => {
                self.touched = true;
                return;
            }
            ast::Stmt::With(w)
                if w.items.iter().any(|item| {
                    item.optional_vars
                        .as_deref()
                        .is_some_and(|v| expr_contains_store_name(v, self.var_name))
                }) =>
            {
                self.touched = true;
                return;
            }
            ast::Stmt::Try(t)
                if t.handlers.iter().any(|h| {
                    let ast::ExceptHandler::ExceptHandler(handler) = h;
                    handler
                        .name
                        .as_ref()
                        .is_some_and(|n| n.as_str() == self.var_name)
                }) =>
            {
                self.touched = true;
                return;
            }
            ast::Stmt::Import(imp)
                if imp.names.iter().any(|a| {
                    a.asname
                        .as_ref()
                        .map_or(a.name.as_str().split('.').next().unwrap_or(""), |n| {
                            n.as_str()
                        })
                        == self.var_name
                }) =>
            {
                self.touched = true;
                return;
            }
            ast::Stmt::ImportFrom(imp)
                if imp.names.iter().any(|a| {
                    a.asname.as_ref().map_or(a.name.as_str(), |n| n.as_str()) == self.var_name
                }) =>
            {
                self.touched = true;
                return;
            }
            _ => {}
        }
        walk_stmt(self, stmt);
    }

    fn visit_pattern(&mut self, pattern: &'ast ast::Pattern) {
        if self.touched {
            return;
        }
        match pattern {
            ast::Pattern::MatchAs(p)
                if p.name.as_ref().is_some_and(|n| n.as_str() == self.var_name) =>
            {
                self.touched = true;
                return;
            }
            ast::Pattern::MatchStar(p)
                if p.name.as_ref().is_some_and(|n| n.as_str() == self.var_name) =>
            {
                self.touched = true;
                return;
            }
            ast::Pattern::MatchMapping(p)
                if p.rest().is_some_and(|n| n.as_str() == self.var_name) =>
            {
                self.touched = true;
                return;
            }
            _ => {}
        }
        walk_pattern(self, pattern);
    }

    fn visit_expr(&mut self, expr: &'ast ast::Expr) {
        if self.touched {
            return;
        }
        match expr {
            ast::Expr::Named(named) if expr_contains_store_name(&named.target, self.var_name) => {
                self.touched = true;
                return;
            }
            ast::Expr::Call(call)
                if matches!(
                    call.func.as_ref(),
                    ast::Expr::Attribute(attr)
                        if attr.attr.as_str() == self.method_name
                            && matches!(attr.value.as_ref(), ast::Expr::Name(n) if n.id.as_str() == self.var_name)
                ) =>
            {
                self.touched = true;
                return;
            }
            _ => {}
        }
        walk_expr(self, expr);
    }
}

fn stmt_touches_var_or_method(stmt: &ast::Stmt, var_name: &str, method_name: &str) -> bool {
    let mut visitor = TouchVisitor {
        var_name,
        method_name,
        touched: false,
    };
    visitor.visit_stmt(stmt);
    visitor.touched
}

fn expr_contains_store_name(expr: &ast::Expr, var_name: &str) -> bool {
    match expr {
        ast::Expr::Name(n) => n.id.as_str() == var_name,
        ast::Expr::Tuple(t) => t.elts.iter().any(|e| expr_contains_store_name(e, var_name)),
        ast::Expr::List(l) => l.elts.iter().any(|e| expr_contains_store_name(e, var_name)),
        ast::Expr::Starred(s) => expr_contains_store_name(&s.value, var_name),
        _ => false,
    }
}
