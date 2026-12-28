use std::collections::BTreeSet;

use ruff_db::files::File;
use ruff_db::parsed::{ParsedModuleRef, parsed_module};
use ruff_python_ast as ast;
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::{FxHashMap, FxHashSet};
use ty_module_resolver::{ModuleName, file_to_module, resolve_real_module};
use ty_python_core::ProgramFile;
use ty_python_core::definition::DefinitionKind;
use ty_python_semantic::Db as SemanticDb;

use crate::types::db::XpxDb;
use crate::types::provider::{
    ProbeId, TyTypeProvider, TypeEvidence, TypeProvider, TypeUncertainty,
    same_file_definition_value,
};

const MAX_CALLER_DEPTH: usize = 6;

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
}

/// Walks executable first-party imports and enclosing package `__init__.py` files using
/// `ty_module_resolver::resolve_real_module` (NOT typing-mode `resolve_module`).
pub fn collect_imported_side_effects(
    db: &XpxDb,
    program_file: ProgramFile<'_>,
) -> ImportedSideEffects {
    let mut effects = ImportedSideEffects::default();
    let mut visited_files: FxHashSet<File> = FxHashSet::default();
    let mut visited_modules: BTreeSet<String> = BTreeSet::new();

    // 1. Walk enclosing package `__init__.py` modules (Python executes these before any submodule).
    let resolver_file = program_file.resolver_file(db);
    if let Some(current_module) = file_to_module(db, resolver_file) {
        let mut ancestor_name = current_module.name(db).parent();
        let mut ancestors = Vec::new();
        while let Some(parent) = ancestor_name {
            ancestors.push(parent.clone());
            ancestor_name = parent.parent();
        }
        for parent in ancestors.into_iter().rev() {
            let importing = program_file.as_importing_file(db);
            if let Some(pkg_mod) = resolve_real_module(db, importing, &parent)
                && let Some(pkg_file) = pkg_mod.file(db)
                && !pkg_file.is_stub(db)
            {
                walk_module_side_effects(
                    db,
                    db.program_file(pkg_file),
                    &mut visited_files,
                    &mut visited_modules,
                    &mut effects,
                );
            }
        }
    }

    // 2. Walk the file itself and its transitive executable imports.
    walk_module_side_effects(
        db,
        program_file,
        &mut visited_files,
        &mut visited_modules,
        &mut effects,
    );

    effects.visited_modules = visited_modules.into_iter().collect();
    effects
}

fn walk_module_side_effects(
    db: &XpxDb,
    program_file: ProgramFile<'_>,
    visited_files: &mut FxHashSet<File>,
    visited_modules: &mut BTreeSet<String>,
    effects: &mut ImportedSideEffects,
) {
    let file = program_file.file(db);
    if file.is_stub(db) || file.path(db).is_vendored_path() || !visited_files.insert(file) {
        return;
    }

    if let Some(module) = file_to_module(db, program_file.resolver_file(db)) {
        visited_modules.insert(module.name(db).as_str().to_string());
    }

    let parsed = parsed_module(db, program_file.python_file(db)).load(db);
    let body = &parsed.syntax().body;

    // Collect alias bindings for plotly/pandas modules in this file.
    let mut pio_aliases = BTreeSet::new();
    let mut px_aliases = BTreeSet::new();
    let mut plotly_aliases = BTreeSet::new();
    let mut pd_aliases = BTreeSet::new();
    let mut imports_to_follow: Vec<(Option<String>, u32)> = Vec::new();

    for stmt in body {
        match stmt {
            ast::Stmt::Import(imp) => {
                for alias in &imp.names {
                    let target = alias.name.as_str();
                    let local = alias.asname.as_ref().map_or(target, |a| a.as_str());
                    match target {
                        "plotly.io" => {
                            pio_aliases.insert(local.to_string());
                        }
                        "plotly.express" => {
                            px_aliases.insert(local.to_string());
                        }
                        "plotly" => {
                            plotly_aliases.insert(local.to_string());
                        }
                        "pandas" => {
                            pd_aliases.insert(local.to_string());
                        }
                        _ => {
                            imports_to_follow.push((Some(target.to_string()), 0));
                        }
                    }
                }
            }
            ast::Stmt::ImportFrom(imp) => {
                let module_str = imp.module.as_ref().map(|m| m.as_str().to_string());
                if module_str.as_deref() == Some("plotly") {
                    for alias in &imp.names {
                        let local = alias
                            .asname
                            .as_ref()
                            .map_or(alias.name.as_str(), |a| a.as_str());
                        if alias.name.as_str() == "io" {
                            pio_aliases.insert(local.to_string());
                        } else if alias.name.as_str() == "express" {
                            px_aliases.insert(local.to_string());
                        }
                    }
                } else {
                    imports_to_follow.push((module_str, imp.level));
                }
            }
            _ => {}
        }
    }

    scan_body_for_side_effects(
        body,
        &pio_aliases,
        &px_aliases,
        &plotly_aliases,
        &pd_aliases,
        effects,
    );

    let importing_file = program_file.as_importing_file(db);
    for (mod_name_str, level) in imports_to_follow {
        let Ok(mod_name) =
            ModuleName::from_identifier_parts(db, importing_file, mod_name_str.as_deref(), level)
        else {
            continue;
        };
        let Some(resolved) = resolve_real_module(db, importing_file, &mod_name) else {
            continue;
        };
        let Some(target_file) = resolved.file(db) else {
            continue;
        };
        if target_file.is_stub(db) || target_file.path(db).is_vendored_path() {
            continue;
        }
        walk_module_side_effects(
            db,
            db.program_file(target_file),
            visited_files,
            visited_modules,
            effects,
        );
    }
}

fn scan_body_for_side_effects(
    body: &[ast::Stmt],
    pio_aliases: &BTreeSet<String>,
    px_aliases: &BTreeSet<String>,
    plotly_aliases: &BTreeSet<String>,
    pd_aliases: &BTreeSet<String>,
    effects: &mut ImportedSideEffects,
) {
    for stmt in body {
        match stmt {
            ast::Stmt::Assign(assign) => {
                for target in &assign.targets {
                    if let Some(parts) = attr_chain(target) {
                        classify_attr_assignment(
                            &parts,
                            pio_aliases,
                            px_aliases,
                            plotly_aliases,
                            pd_aliases,
                            effects,
                        );
                    }
                }
            }
            ast::Stmt::Expr(expr_stmt) => {
                if let ast::Expr::Call(call) = expr_stmt.value.as_ref()
                    && let Some(parts) = attr_chain(&call.func)
                    && parts.len() == 2
                    && pd_aliases.contains(parts[0])
                    && parts[1] == "set_option"
                    && let Some(ast::Expr::StringLiteral(lit)) = call.arguments.find_positional(0)
                    && lit.value.to_str() == "plotting.backend"
                {
                    effects.pandas_plotting_backend = true;
                }
            }
            _ => {}
        }
    }
}

fn classify_attr_assignment(
    parts: &[&str],
    pio_aliases: &BTreeSet<String>,
    px_aliases: &BTreeSet<String>,
    plotly_aliases: &BTreeSet<String>,
    pd_aliases: &BTreeSet<String>,
    effects: &mut ImportedSideEffects,
) {
    match parts {
        [root, "templates", "default"] if pio_aliases.contains(*root) => {
            effects.plotly_global_template = true;
        }
        [root, "io", "templates", "default"] if plotly_aliases.contains(*root) => {
            effects.plotly_global_template = true;
        }
        [root, "defaults", "template"] if px_aliases.contains(*root) => {
            effects.plotly_express_template = true;
        }
        [root, "express", "defaults", "template"] if plotly_aliases.contains(*root) => {
            effects.plotly_express_template = true;
        }
        [root, "options", "plotting", "backend"] if pd_aliases.contains(*root) => {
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

/// Checks whether a parameter load `param_name` inside `func` is provably backed by expressions
/// satisfying `predicate` across all direct intra-file callers (following `outer -> inner` chains),
/// while rejecting mixed callers, decorated/wrapped functions, escaped/passed references
/// (`handed_on`), `*args`/`**kwargs` (`spread`), default-fallback omissions, rebound parameters,
/// uncalled functions, and class methods.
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

/// Convenience helper checking whether `expr` matches `probe` directly via `ty` OR (for an
/// unannotated function parameter) via bounded intra-file caller-argument propagation.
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
    let Some(func) = enclosing_func else {
        return direct;
    };
    let ast::Expr::Name(name) = expr else {
        return direct;
    };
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
        TypeEvidence::unmatched(
            caller_res.uncertainty,
            direct.matched_fqns,
            direct.display_summary,
            caller_res.reason,
        )
    }
}

struct CallerTraversal<'a, 'db, 'ast> {
    index: &'a ModuleCallIndex<'ast>,
    provider: &'a TyTypeProvider<'db>,
    visited_fns: FxHashSet<&'ast str>,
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
        let fn_name = func.name.as_str();
        if !self.visited_fns.insert(fn_name) {
            return Err("recursive caller cycle".to_string());
        }

        // Must be a top-level undecorated function (reject methods & `@wrapped`).
        if !self.index.top_level_functions.contains_key(fn_name) {
            return Err("function is not a top-level function".to_string());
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

        let param_name = param_use.id.as_str();
        let Some(param_slot) = find_param_slot(&func.parameters, param_name) else {
            return Err("parameter not found in signature".to_string());
        };

        let Some(calls) = self.index.direct_calls.get(fn_name) else {
            return Err("function has no direct callers".to_string());
        };

        for call_site in calls {
            if has_star_or_kw_spread(&call_site.call.arguments) {
                return Err("call uses *args or **kwargs spread".to_string());
            }
            let Some(arg_expr) = extract_argument_for_slot(&call_site.call.arguments, param_slot)
            else {
                return Err("call omits parameter (uses default)".to_string());
            };

            // If the argument is a bare parameter of the caller function, recurse up the chain.
            if let ast::Expr::Name(arg_name) = arg_expr
                && let Some(caller_func) = call_site.enclosing_func
                && find_param_slot(&caller_func.parameters, arg_name.id.as_str()).is_some()
            {
                self.collect(caller_func, arg_name, depth + 1)?;
            } else {
                self.out.push(arg_expr);
            }
        }

        self.visited_fns.remove(fn_name);
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
enum ParamSlot<'a> {
    PositionalOrKeyword { index: usize, name: &'a str },
    KeywordOnly { name: &'a str },
}

fn find_param_slot<'a>(params: &'a ast::Parameters, name: &str) -> Option<ParamSlot<'a>> {
    for (idx, param) in params
        .posonlyargs
        .iter()
        .chain(params.args.iter())
        .enumerate()
    {
        if param.parameter.name.as_str() == name {
            return Some(ParamSlot::PositionalOrKeyword {
                index: idx,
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
        ParamSlot::PositionalOrKeyword { index, name } => args.find_argument_value(name, index),
        ParamSlot::KeywordOnly { name } => args.find_keyword(name).map(|kw| &kw.value),
    }
}

struct CallSite<'ast> {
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
        for stmt in &module.body {
            if let ast::Stmt::FunctionDef(func) = stmt {
                top_level_functions.insert(func.name.as_str(), func);
            }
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
                            call,
                            enclosing_func: self.current_func,
                        });
                    // Visit arguments only (not `callee` itself so direct calls don't mark it escaped).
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
/// `reaching_definitions` identifies all bindings unambiguously.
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

/// Checks whether a statement in `stmts` prior to `use_offset` invokes `var_name.<method>(...)`
/// matching `pred` (for non-rebinding state mutation proofs like `forecaster.fit(..., prediction_intervals=...)`
/// or `forecaster.forecast(..., fitted=True)`).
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
    for stmt in stmts {
        if stmt.range().start() >= before_range.start() {
            break;
        }
        let call_opt = match stmt {
            ast::Stmt::Expr(expr_stmt) => expr_stmt.value.as_call_expr(),
            ast::Stmt::Assign(assign) => assign.value.as_call_expr(),
            _ => None,
        };
        if let Some(call) = call_opt
            && let ast::Expr::Attribute(attr) = call.func.as_ref()
            && attr.attr.as_str() == method_name
            && let ast::Expr::Name(recv) = attr.value.as_ref()
            && recv.id.as_str() == var_name
            && pred(call)
        {
            return true;
        }
    }
    false
}
