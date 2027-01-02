use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::path::Path;

use ruff_diagnostics::{Edit, Fix, IsolationLevel};
use ruff_python_ast::helpers::any_over_body;
use ruff_python_ast::token::Tokens;
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{
    Comprehension, Expr, ModModule, Pattern, PythonVersion, Stmt, TypeParam, TypeParams,
};
use ruff_python_codegen::Stylist;
use ruff_python_index::Indexer;
use ruff_python_semantic::{
    BindingId, BindingKind, Imported, ScopeId, ScopeKind, SemanticModel, SemanticModelFlags,
};
use ruff_source_file::LineIndex;
use ruff_text_size::{Ranged, TextRange, TextSize};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::config::Config;
use crate::diagnostic::{Diagnostic, IMPORT_ALIAS_ISOLATION_GROUP};
use crate::edits::{AliasRenames, TokenRenameIndex};
use crate::registry::{Pack, PackSet, RuleMeta, RuleSet, Severity};
use crate::rules;
use crate::semantic_driver::{build_semantic_model, collect_imported_modules};
use crate::suppression::{
    MetaEmitContext, SuppressionContext, apply_suppressions, check_suppressions_only,
};

#[derive(Clone, Copy)]
pub(crate) struct ModuleInput<'a> {
    pub module: &'a ModModule,
    pub tokens: &'a Tokens,
}

#[derive(Clone, Copy)]
struct CachedSingleRootImport {
    sample_binding: BindingId,
    all_unconditional: bool,
    earliest_stmt_end: Option<TextSize>,
}

pub struct Checker<'a> {
    source: &'a str,
    tokens: &'a Tokens,
    path: &'a Path,
    module_body: &'a [Stmt],
    locator: OnceCell<LineIndex>,
    indexer: OnceCell<Indexer>,
    stylist: OnceCell<Stylist<'a>>,
    enables_metadata_routing: OnceCell<bool>,
    pub(crate) multiprocessing_cache: OnceCell<rules::multiprocessing::ModuleCache>,
    semantic: SemanticModel<'a>,
    scope_for_range: FxHashMap<TextRange, ScopeId>,
    non_assign_names: FxHashSet<&'a str>,
    externally_rebound: FxHashMap<ScopeId, FxHashSet<Cow<'a, str>>>,
    rename_index: OnceCell<TokenRenameIndex<'a>>,
    alias_renames: OnceCell<AliasRenames<'a>>,
    pub(crate) module_private_renames: FxHashMap<&'a str, TextRange>,
    pub(crate) isolated_edits: RefCell<FxHashSet<Edit>>,
    eval_scope: Cell<Option<ScopeId>>,
    active_packs: PackSet,
    rule_set: &'a RuleSet,
    config: &'a Config,
    first_declaration_cache: FxHashMap<(ScopeId, &'a str), Option<TextRange>>,
    single_root_import_cache: RefCell<FxHashMap<BindingId, Option<CachedSingleRootImport>>>,
    pub(crate) class_binding_end_cache: RefCell<FxHashMap<BindingId, Option<TextSize>>>,
    active_type_params: Vec<(ScopeId, &'a str)>,
    function_signature_tp_start: Option<usize>,
    loop_depth: u32,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Checker<'a> {
    pub fn check_module(
        module: &'a ModModule,
        tokens: &'a Tokens,
        source: &'a str,
        path: &'a Path,
        rule_set: &'a RuleSet,
    ) -> Vec<Diagnostic> {
        Self::check_module_with_config(
            module,
            tokens,
            source,
            path,
            rule_set,
            Config::shared_default(),
        )
    }

    pub fn check_module_with_config(
        module: &'a ModModule,
        tokens: &'a Tokens,
        source: &'a str,
        path: &'a Path,
        rule_set: &'a RuleSet,
        config: &'a Config,
    ) -> Vec<Diagnostic> {
        Self::check_input(
            ModuleInput { module, tokens },
            source,
            path,
            rule_set,
            config,
        )
    }

    pub(crate) fn check_input(
        input: ModuleInput<'a>,
        source: &'a str,
        path: &'a Path,
        rule_set: &'a RuleSet,
        config: &'a Config,
    ) -> Vec<Diagnostic> {
        let module = input.module;
        let tokens = input.tokens;
        let imported_roots = collect_imported_modules(&module.body);
        let active_packs = rule_set.active_packs(&imported_roots);
        if active_packs.is_empty() {
            if !source.contains("xpx:") {
                return Vec::new();
            }
            return check_suppressions_only(source, tokens, path, rule_set, config);
        }

        let mut build = build_semantic_model(module, path, config.target_version());
        if module_has_future_annotations(&module.body) {
            build.semantic.flags |= SemanticModelFlags::FUTURE_ANNOTATIONS;
        }
        let mut checker = Checker {
            source,
            tokens,
            path,
            module_body: &module.body,
            locator: OnceCell::new(),
            indexer: OnceCell::new(),
            stylist: OnceCell::new(),
            enables_metadata_routing: OnceCell::new(),
            multiprocessing_cache: OnceCell::new(),
            semantic: build.semantic,
            scope_for_range: build.scope_for_range,
            non_assign_names: build.non_assign_names,
            externally_rebound: build.externally_rebound,
            rename_index: OnceCell::new(),
            alias_renames: OnceCell::new(),
            module_private_renames: FxHashMap::default(),
            isolated_edits: RefCell::default(),
            eval_scope: Cell::new(None),
            active_packs,
            rule_set,
            config,
            first_declaration_cache: FxHashMap::default(),
            single_root_import_cache: RefCell::default(),
            class_binding_end_cache: RefCell::default(),
            active_type_params: Vec::new(),
            function_signature_tp_start: None,
            loop_depth: 0,
            diagnostics: Vec::new(),
        };

        rules::check_module(&mut checker, module);
        checker.visit_body(&module.body);
        checker.finish_diagnostics(path);
        checker.diagnostics
    }

    fn finish_diagnostics(&mut self, suppression_path: &Path) {
        self.isolate_import_fixes();
        if self.source.contains("xpx:") {
            let mut diagnostics = std::mem::take(&mut self.diagnostics);
            let ctx = SuppressionContext {
                meta: MetaEmitContext {
                    source: self.source,
                    path: suppression_path,
                    locator: self.locator(),
                    rule_set: self.rule_set,
                    config: self.config,
                },
                tokens: self.tokens,
                indexer: self.indexer(),
            };
            apply_suppressions(&ctx, &mut diagnostics);
            self.diagnostics = diagnostics;
        }
    }

    // A module-private rename can be reported before a conflicting import is requested.
    // Match the exact Ruff edit once all fixes are known, including for rules whose
    // import helper returns only an Edit.
    fn isolate_import_fixes(&mut self) {
        let isolated = self.isolated_edits.get_mut();
        if isolated.is_empty() {
            return;
        }
        for diagnostic in &mut self.diagnostics {
            if let Some(fix) = &diagnostic.fix
                && fix.edits().iter().any(|edit| isolated.contains(edit))
            {
                diagnostic.fix = diagnostic
                    .fix
                    .take()
                    .map(|fix| fix.isolate(IsolationLevel::Group(IMPORT_ALIAS_ISOLATION_GROUP)));
            }
        }
    }

    #[must_use]
    pub const fn config(&self) -> &'a Config {
        self.config
    }

    #[inline]
    #[must_use]
    pub const fn in_function_signature(&self) -> bool {
        self.function_signature_tp_start.is_some()
    }

    #[inline]
    fn is_shadowed_by_current_func_type_param(&self, name: &str) -> bool {
        self.function_signature_tp_start.is_some_and(|start| {
            self.active_type_params[start..]
                .iter()
                .any(|&(_, tp_name)| tp_name == name)
        })
    }

    /// Returns `true` if `name` is shadowed by an enclosing PEP 695 type parameter whose owner
    /// scope is at least as close as `binding_scope` (so an inner lexical re-import inside a
    /// generic function or class body wins over the outer type parameter, and a class-local
    /// binding in the active class scope wins over a method/type-alias type parameter per PEP 695).
    #[inline]
    #[must_use]
    pub fn is_shadowed_by_active_type_param(
        &self,
        name: &str,
        binding_scope: Option<ScopeId>,
    ) -> bool {
        self.is_shadowed_by_type_param_in_scope(name, binding_scope, self.semantic.scope_id, None)
    }

    #[must_use]
    pub fn target_version(&self) -> PythonVersion {
        self.config.target_version()
    }

    pub(crate) fn is_shadowed_by_type_param_in_scope(
        &self,
        name: &str,
        binding_scope: Option<ScopeId>,
        eval_scope: ScopeId,
        decorated_func: Option<&ruff_python_ast::StmtFunctionDef>,
    ) -> bool {
        // A decorator runs before the function's own type parameters become active.
        let own_params = decorated_func
            .and_then(|func| func.type_params.as_ref())
            .map_or(0, |params| params.type_params.len());
        let Some(&(tp_owner_scope, _)) = self
            .active_type_params
            .iter()
            .rev()
            .skip(own_params)
            .find(|&&(_, tp_name)| tp_name == name)
        else {
            return false;
        };
        let Some(bound_scope) = binding_scope else {
            return true;
        };
        if bound_scope == tp_owner_scope {
            return !(eval_scope == bound_scope
                && matches!(self.semantic.scopes[bound_scope].kind, ScopeKind::Class(_)));
        }
        // Check whether `bound_scope` lies strictly inside `tp_owner_scope` along the current
        // scope chain; if so, the inner lexical binding shadows the type parameter.
        for ancestor in self.semantic.scopes.ancestor_ids(eval_scope) {
            if ancestor == bound_scope {
                return false;
            }
            if ancestor == tp_owner_scope {
                return true;
            }
        }
        true
    }

    // A guard runs in the scope that owns its statement, even when the guarded
    // expression appears in a nested definition with shadowing parameters.
    pub(crate) fn guard_scope(&self, stmt: &Stmt) -> ScopeId {
        let semantic = self.semantic();
        semantic
            .current_scope_ids()
            .find(|&id| match semantic.scopes[id].kind {
                ScopeKind::Function(f) => f.range().contains_range(stmt.range()),
                ScopeKind::Class(c) => c.range().contains_range(stmt.range()),
                _ => false,
            })
            .unwrap_or_else(ScopeId::global)
    }

    #[must_use]
    pub fn semantic(&self) -> &SemanticModel<'a> {
        &self.semantic
    }

    #[must_use]
    pub fn source(&self) -> &'a str {
        self.source
    }

    #[must_use]
    pub fn tokens(&self) -> &'a Tokens {
        self.tokens
    }

    pub(crate) fn rename_index(&self) -> &TokenRenameIndex<'a> {
        self.rename_index
            .get_or_init(|| TokenRenameIndex::build(self))
    }

    pub(crate) fn alias_renames(&self) -> &AliasRenames<'a> {
        self.alias_renames.get_or_init(|| AliasRenames::build(self))
    }

    pub(crate) fn externally_rebound(&self, scope: ScopeId, name: &str) -> bool {
        self.externally_rebound
            .get(&scope)
            .is_some_and(|names| names.contains(name))
    }

    #[must_use]
    pub fn path(&self) -> &'a Path {
        self.path
    }

    #[must_use]
    pub fn module_body(&self) -> &'a [Stmt] {
        self.module_body
    }

    #[must_use]
    pub fn stylist(&self) -> &Stylist<'a> {
        self.stylist
            .get_or_init(|| Stylist::from_tokens(self.tokens, self.source))
    }

    #[must_use]
    pub fn slice<T: Ranged>(&self, node: T) -> &'a str {
        &self.source[node.range()]
    }

    #[must_use]
    pub fn locator(&self) -> &LineIndex {
        self.locator
            .get_or_init(|| LineIndex::from_source_text(self.source))
    }

    #[must_use]
    pub fn indexer(&self) -> &Indexer {
        self.indexer
            .get_or_init(|| Indexer::from_tokens(self.tokens, self.source))
    }

    /// Cached check for whether the module passes a non-`False` `enable_metadata_routing` keyword.
    #[must_use]
    pub fn enables_sklearn_metadata_routing(&self) -> bool {
        *self.enables_metadata_routing.get_or_init(|| {
            self.source.contains("enable_metadata_routing")
                && any_over_body(self.module_body, |expr| {
                    let Expr::Call(call) = expr else {
                        return false;
                    };
                    call.arguments
                        .find_keyword("enable_metadata_routing")
                        .is_some_and(
                            |kw| !matches!(kw.value, Expr::BooleanLiteral(ref b) if !b.value),
                        )
                })
        })
    }

    /// Before PEP 701, a generated literal can close an enclosing f-string.
    #[must_use]
    pub fn can_insert_quoted_string(&self) -> bool {
        !self
            .semantic()
            .current_expressions()
            .any(Expr::is_f_string_expr)
    }

    #[must_use]
    pub fn in_loop(&self) -> bool {
        self.loop_depth > 0
    }

    #[inline]
    #[must_use]
    pub const fn is_pack_active(&self, pack: Pack) -> bool {
        self.active_packs.contains(pack)
    }

    #[inline]
    #[must_use]
    pub fn is_rule_enabled(&self, rule: &'static RuleMeta) -> bool {
        self.is_rule_id_enabled(rule.pack, rule.id)
    }

    #[inline]
    pub(crate) fn is_rule_id_enabled(&self, pack: Pack, id: &str) -> bool {
        self.active_packs.contains(pack) && self.rule_set.is_id_enabled(id)
    }

    /// Look up the [`ScopeId`] created by a scope-defining node (`FunctionDef`, `ClassDef`,
    /// `Lambda`, or comprehension) by its range.
    #[must_use]
    pub fn scope_id_for_range(&self, range: TextRange) -> Option<ScopeId> {
        self.scope_for_range.get(&range).copied()
    }

    /// The scope where the expression being resolved runs, including assignment origins.
    pub(crate) fn evaluation_scope(&self) -> ScopeId {
        self.eval_scope.get().unwrap_or(self.semantic.scope_id)
    }

    /// Evaluate `f` with `eval_scope` temporarily bound to `scope_id`.
    pub fn with_eval_scope<R>(&self, scope_id: ScopeId, f: impl FnOnce() -> R) -> R {
        let prev = self.eval_scope.replace(Some(scope_id));
        let out = f();
        self.eval_scope.set(prev);
        out
    }

    /// Returns `true` if `name` is bound anywhere in the file as a parameter, loop var,
    /// `with` var, exception target, or walrus target.
    #[must_use]
    pub fn has_non_assign_binding_in_module(&self, name: &str) -> bool {
        self.non_assign_names.contains(name)
    }

    /// Resolve a name expression's effective binding in the active evaluation scope.
    ///
    /// In Python, function/lambda/comprehension scopes bind locals statically across the entire
    /// scope (handling loop-carried reads before local assignment), whereas module and class
    /// bodies execute sequentially and use the recorded point-in-time `resolve_name` binding.
    fn resolve_effective_binding(&self, name: &ruff_python_ast::ExprName) -> Option<BindingId> {
        let s = name.id.as_str();
        let active_scope = self.evaluation_scope();
        for sid in self.semantic.scopes.ancestor_ids(active_scope) {
            let scope = &self.semantic.scopes[sid];
            match scope.kind {
                ScopeKind::Generator { .. } => {
                    if let Some(local_bid) = scope.get(s) {
                        return Some(local_bid);
                    }
                }
                ScopeKind::Function(_) | ScopeKind::Lambda(_) => {
                    if let Some(local_bid) = scope.get(s) {
                        return Some(local_bid);
                    }
                    break;
                }
                _ => break,
            }
        }
        if let Some(id) = self.semantic.resolve_name(name) {
            return Some(id);
        }
        self.semantic
            .lookup_symbol_in_scope(s, active_scope, false)
            .binding_id()
    }

    /// Returns `true` if every binding of `expr`'s head identifier in its owning scope resolves to
    /// an import rooted at `root_module` (guarding against competing/conditional imports, star
    /// imports, or loop-carried local shadowing). Cached per `(owning_scope, name)` so repeated
    /// imports and calls run in O(1) amortized time.
    #[must_use]
    pub fn resolves_unambiguously_to_module(&self, expr: &Expr, root_module: &str) -> bool {
        if root_module == "builtins" {
            return self.resolves_unambiguously_to_any_module(expr, &[root_module]);
        }
        self.cached_single_root_import(expr, root_module).is_some()
    }

    /// Returns `(owning_scope, earliest_import_end)` when every binding of `expr`'s head
    /// identifier in its owning scope is an unconditional import rooted at `root_module` with a
    /// consistent imported member (O(1) amortized via [`Self::single_root_import_cache`]).
    #[must_use]
    pub fn unconditional_module_import_end(
        &self,
        expr: &Expr,
        root_module: &str,
    ) -> Option<(ScopeId, TextSize)> {
        let (scope, info) = self.cached_single_root_import(expr, root_module)?;
        info.all_unconditional
            .then_some(info.earliest_stmt_end)
            .flatten()
            .map(|end| (scope, end))
    }

    fn cached_single_root_import(
        &self,
        expr: &Expr,
        root_module: &str,
    ) -> Option<(ScopeId, CachedSingleRootImport)> {
        let head = expr_head_name(expr)?;
        let bid = self.resolve_effective_binding(head)?;
        let owning_scope = self.semantic.binding(bid).scope;
        let latest_bid = self.semantic.scopes[owning_scope].get(head.id.as_str())?;
        let cached = if let Some(&entry) = self.single_root_import_cache.borrow().get(&latest_bid) {
            entry
        } else {
            let entry = self.compute_single_root_import(owning_scope, head.id.as_str());
            self.single_root_import_cache
                .borrow_mut()
                .insert(latest_bid, entry);
            entry
        }?;
        let sample = self
            .semantic
            .binding(cached.sample_binding)
            .as_any_import()?;
        (sample.qualified_name().segments().first() == Some(&root_module))
            .then_some((owning_scope, cached))
    }

    fn compute_single_root_import(
        &self,
        owning_scope: ScopeId,
        name: &str,
    ) -> Option<CachedSingleRootImport> {
        if self.semantic.scopes[owning_scope].uses_star_imports()
            || self.externally_rebound(owning_scope, name)
        {
            return None;
        }
        let mut expected: Option<(BindingId, bool, ruff_python_semantic::AnyImport<'_, 'a>)> = None;
        let mut all_unconditional = true;
        let mut earliest_stmt_end: Option<TextSize> = None;
        let mut all_have_stmts = true;

        for candidate_id in self.semantic.scopes[owning_scope].get_all(name) {
            let b = self.semantic.binding(candidate_id);
            if matches!(b.kind, BindingKind::Annotation) {
                continue;
            }
            if self.semantic.rebinding_scopes(candidate_id).is_some() {
                return None;
            }
            let import = b.as_any_import()?;
            let segments = import.qualified_name().segments();
            let root = *segments.first()?;
            let is_submodule = matches!(b.kind, BindingKind::SubmoduleImport(_));
            let tail: &[&str] = if is_submodule { &[] } else { &segments[1..] };
            if let Some((_, prev_sub, ref prev_import)) = expected {
                let prev_segments = prev_import.qualified_name().segments();
                let prev_tail: &[&str] = if prev_sub { &[] } else { &prev_segments[1..] };
                if prev_segments.first() != Some(&root) || prev_tail != tail {
                    return None;
                }
            } else {
                expected = Some((candidate_id, is_submodule, import));
            }
            if let Some(stmt) = b.statement(&self.semantic) {
                all_unconditional &=
                    crate::edits::is_unconditional_in_scope(self, owning_scope, stmt);
                earliest_stmt_end =
                    Some(earliest_stmt_end.map_or(stmt.end(), |prev| prev.min(stmt.end())));
            } else {
                all_unconditional = false;
                all_have_stmts = false;
            }
        }

        let (sample_binding, _, _) = expected?;
        Some(CachedSingleRootImport {
            sample_binding,
            all_unconditional,
            earliest_stmt_end: all_have_stmts.then_some(earliest_stmt_end).flatten(),
        })
    }

    /// Returns the earliest eligible variable declaration range for `(scope_id, name)`, cached
    /// per `(scope_id, name)` so repeated reassignments run in O(1) amortized time. Returns `None`
    /// when the name rebinds an enclosing variable via `global`/`nonlocal`.
    pub fn first_variable_declaration_range(
        &mut self,
        scope_id: ScopeId,
        name: &'a str,
    ) -> Option<TextRange> {
        if let Some(&cached) = self.first_declaration_cache.get(&(scope_id, name)) {
            return cached;
        }
        let scope = &self.semantic.scopes[scope_id];
        let mut earliest: Option<TextRange> = None;
        for bid in scope.get_all(name) {
            let binding = self.semantic.binding(bid);
            match binding.kind {
                BindingKind::Global(Some(_)) | BindingKind::Nonlocal(_, _) => {
                    earliest = None;
                    break;
                }
                BindingKind::Global(None)
                | BindingKind::Deletion
                | BindingKind::UnboundException(_)
                | BindingKind::Builtin => {}
                _ => {
                    // `Scope::get_all` iterates newest-to-oldest, so the last matching binding is earliest.
                    earliest = Some(binding.range());
                }
            }
        }
        self.first_declaration_cache
            .insert((scope_id, name), earliest);
        earliest
    }

    /// Returns `true` if every binding of `expr`'s head identifier in its owning scope resolves to
    /// an import rooted at one of `root_modules` with a consistent imported member (supporting
    /// compatibility fallbacks such as `typing` / `typing_extensions` while rejecting competing
    /// imports, star imports, or loop-carried local shadowing).
    #[must_use]
    pub fn resolves_unambiguously_to_any_module(&self, expr: &Expr, root_modules: &[&str]) -> bool {
        let Some(head) = expr_head_name(expr) else {
            return false;
        };
        let Some(bid) = self.resolve_effective_binding(head) else {
            return false;
        };
        self.scope_bindings_tail_for_any_module(
            self.semantic.binding(bid).scope,
            head.id.as_str(),
            root_modules,
        )
        .is_some()
    }

    /// Resolves `expr` in deferred annotation/type-alias evaluation contexts against the complete
    /// post-pass symbol table (using `ScopeId::global()` when `use_module_globals` is true,
    /// matching PEP 563 `typing.get_type_hints(func)`), returning:
    /// - `Some(true)` if every binding in the resolved scope unambiguously refers to
    ///   `<root>.<member>` with `<root>` in `root_modules` (and is not shadowed by an active PEP
    ///   695 type parameter),
    /// - `Some(false)` if bound to anything else (or shadowed/ambiguous),
    /// - `None` if `expr`'s head identifier is unbound in the effective lookup scope.
    #[must_use]
    pub fn resolve_deferred_member_in_modules(
        &self,
        expr: &Expr,
        root_modules: &[&str],
        member: &str,
        use_module_globals: bool,
    ) -> Option<bool> {
        let (head, attr_segments) = expr_head_and_attrs(expr)?;
        let (sym_bid, from_globals) = if use_module_globals {
            if self.is_shadowed_by_current_func_type_param(head.id.as_str()) {
                return Some(false);
            }
            match self
                .semantic
                .lookup_symbol_in_scope(head.id.as_str(), ScopeId::global(), false)
                .binding_id()
            {
                Some(bid) => (bid, true),
                None => (
                    self.semantic.lookup_symbol(head.id.as_str()).binding_id()?,
                    false,
                ),
            }
        } else {
            (
                self.semantic.lookup_symbol(head.id.as_str()).binding_id()?,
                false,
            )
        };
        let owning_scope = self.semantic.binding(sym_bid).scope;
        if !from_globals
            && self.is_shadowed_by_active_type_param(head.id.as_str(), Some(owning_scope))
        {
            return Some(false);
        }
        let Some((is_submodule, import)) =
            self.scope_bindings_tail_for_any_module(owning_scope, head.id.as_str(), root_modules)
        else {
            return Some(false);
        };
        let binding_tail: &[&str] = if is_submodule {
            &[]
        } else {
            &import.qualified_name().segments()[1..]
        };
        let matches = match (binding_tail, attr_segments.as_slice()) {
            ([], [only]) | ([only], []) => *only == member,
            _ => false,
        };
        Some(matches)
    }

    /// Returns the owning scope of `expr`'s eagerly resolved head binding, if bound.
    #[must_use]
    pub fn eager_head_binding_scope(&self, expr: &Expr) -> Option<ScopeId> {
        let head = expr_head_name(expr)?;
        let bid = self.resolve_effective_binding(head)?;
        Some(self.semantic.binding(bid).scope)
    }

    fn scope_bindings_tail_for_any_module<'b>(
        &'b self,
        owning_scope: ScopeId,
        name: &str,
        root_modules: &[&str],
    ) -> Option<(bool, ruff_python_semantic::AnyImport<'b, 'a>)> {
        if self.semantic.scopes[owning_scope].uses_star_imports()
            || self.externally_rebound(owning_scope, name)
        {
            return None;
        }
        let mut expected: Option<(bool, ruff_python_semantic::AnyImport<'b, 'a>)> = None;
        for candidate_id in self.semantic.scopes[owning_scope].get_all(name) {
            let b = self.semantic.binding(candidate_id);
            if matches!(b.kind, BindingKind::Annotation)
                || (matches!(b.kind, BindingKind::Builtin) && root_modules.contains(&"builtins"))
            {
                continue;
            }
            if self.semantic.rebinding_scopes(candidate_id).is_some() {
                return None;
            }
            let import = b.as_any_import()?;
            let segments = import.qualified_name().segments();
            if !segments
                .first()
                .is_some_and(|root| root_modules.contains(root))
            {
                return None;
            }
            // `import a.b` binds `a` to the top-level package `a`, matching `import a` or `import a.c`.
            let is_submodule = matches!(b.kind, BindingKind::SubmoduleImport(_));
            let tail: &[&str] = if is_submodule { &[] } else { &segments[1..] };
            if let Some((prev_sub, ref prev_import)) = expected {
                let prev_tail: &[&str] = if prev_sub {
                    &[]
                } else {
                    &prev_import.qualified_name().segments()[1..]
                };
                if prev_tail != tail {
                    return None;
                }
            } else {
                expected = Some((is_submodule, import));
            }
        }
        expected
    }

    /// Returns `true` if `expr` is a variable whose resolved binding scope binds it solely via
    /// simple assignments (`x = ...` / `x: T = ...`), is not rebound via `global`/`nonlocal`,
    /// and every such assignment satisfies `pred` (evaluated in the assignment's owning scope).
    #[must_use]
    pub fn all_assignments_match<F>(&self, expr: &Expr, pred: F) -> bool
    where
        F: Fn(&'a Expr) -> bool,
    {
        let Expr::Name(name) = expr else {
            return false;
        };
        let Some(binding_id) = self.resolve_effective_binding(name) else {
            return false;
        };
        let owning_scope = self.semantic.binding(binding_id).scope;
        if self.externally_rebound(owning_scope, name.id.as_str()) {
            return false;
        }

        let prev_eval_scope = self.eval_scope.replace(Some(owning_scope));
        let mut saw_assignment = false;
        let mut all_ok = true;

        for bid in self.semantic.scopes[owning_scope].get_all(name.id.as_str()) {
            if self.semantic.rebinding_scopes(bid).is_some() {
                all_ok = false;
                break;
            }
            let binding = self.semantic.binding(bid);
            match &binding.kind {
                BindingKind::Annotation => {}
                BindingKind::Assignment => {
                    let Some(stmt) = binding.statement(&self.semantic) else {
                        all_ok = false;
                        break;
                    };
                    let rhs = match stmt {
                        Stmt::Assign(assign)
                            if assign.targets.len() == 1
                                && matches!(assign.targets[0], Expr::Name(ref t) if t.id == name.id) =>
                        {
                            &assign.value
                        }
                        Stmt::AnnAssign(ann) if matches!(ann.target.as_ref(), Expr::Name(t) if t.id == name.id) =>
                        {
                            let Some(val) = ann.value.as_deref() else {
                                all_ok = false;
                                break;
                            };
                            val
                        }
                        _ => {
                            all_ok = false;
                            break;
                        }
                    };
                    if !pred(rhs) {
                        all_ok = false;
                        break;
                    }
                    saw_assignment = true;
                }
                _ => {
                    all_ok = false;
                    break;
                }
            }
        }

        self.eval_scope.set(prev_eval_scope);
        all_ok && saw_assignment
    }

    pub fn report(
        &mut self,
        rule: &'static RuleMeta,
        range: TextRange,
        message: impl Into<String>,
    ) {
        self.report_full(rule, rule.severity, range, message, None);
    }

    pub fn report_with_fix(
        &mut self,
        rule: &'static RuleMeta,
        range: TextRange,
        message: impl Into<String>,
        fix: Fix,
    ) {
        self.report_full(rule, rule.severity, range, message, Some(fix));
    }

    /// Cite a proven receiver's initializer when a single binding establishes
    /// it. If several assignments match, cite the use rather than picking one.
    pub fn receiver_origin(&self, receiver: &Expr) -> TextRange {
        use ruff_python_semantic::analyze::typing::find_binding_value;

        receiver
            .as_name_expr()
            .and_then(|name| self.semantic.only_binding(name))
            .and_then(|id| find_binding_value(self.semantic.binding(id), &self.semantic))
            .filter(|value| value.end() < receiver.start())
            .map_or_else(|| receiver.range(), Ranged::range)
    }

    pub fn report_fact(
        &mut self,
        rule: &'static RuleMeta,
        range: TextRange,
        message: impl Into<String>,
        fix: Option<Fix>,
        evidence: crate::diagnostic::Evidence,
    ) {
        let mut diagnostic = self.diagnostic(rule, range, message);
        diagnostic.fix = fix;
        diagnostic.evidence.push(evidence);
        self.emit(diagnostic);
    }

    pub fn report_full(
        &mut self,
        rule: &'static RuleMeta,
        severity: Severity,
        range: TextRange,
        message: impl Into<String>,
        fix: Option<Fix>,
    ) {
        if !self.is_rule_enabled(rule) {
            return;
        }
        let mut diagnostic = self.diagnostic(rule, range, message);
        diagnostic.severity = severity;
        diagnostic.fix = fix;
        self.emit(diagnostic);
    }

    pub fn diagnostic(
        &self,
        rule: &'static RuleMeta,
        range: TextRange,
        message: impl Into<String>,
    ) -> Diagnostic {
        let location = self.locator().line_column(range.start(), self.source);
        Diagnostic::new(rule, self.path, range, location, message)
    }

    /// Apply selection and severity overrides before recording a diagnostic.
    pub fn emit(&mut self, mut diagnostic: Diagnostic) {
        if !self.is_rule_enabled(diagnostic.rule) {
            return;
        }
        if !self.config.rules().is_empty() {
            diagnostic.severity = self
                .config
                .effective_severity(diagnostic.rule, diagnostic.severity);
        }
        self.diagnostics.push(diagnostic);
    }

    fn visit_in_scope<F>(&mut self, range: TextRange, reset_loop_depth: bool, f: F)
    where
        F: FnOnce(&mut Self),
    {
        let prev_scope = self.semantic.scope_id;
        let prev_loop = self.loop_depth;
        if let Some(&scope_id) = self.scope_for_range.get(&range) {
            self.semantic.scope_id = scope_id;
        }
        if reset_loop_depth {
            self.loop_depth = 0;
        }
        f(self);
        self.loop_depth = prev_loop;
        self.semantic.scope_id = prev_scope;
    }

    fn visit_comprehension_expr(
        &mut self,
        range: TextRange,
        generators: &'a [Comprehension],
        visit_elts: impl FnOnce(&mut Self),
    ) {
        if let Some(first) = generators.first() {
            self.visit_expr(&first.iter);
        }

        self.visit_in_scope(range, false, |checker| {
            checker.loop_depth += 1;
            for (idx, comp) in generators.iter().enumerate() {
                if idx > 0 {
                    checker.visit_expr(&comp.iter);
                }
                checker.visit_expr(&comp.target);
                for cond in &comp.ifs {
                    checker.visit_expr(cond);
                }
            }
            visit_elts(checker);
            checker.loop_depth -= 1;
        });
    }
}

fn module_has_future_annotations(body: &[Stmt]) -> bool {
    let mut stmts = body.iter();
    if let Some(Stmt::Expr(expr_stmt)) = stmts.clone().next()
        && expr_stmt.value.is_string_literal_expr()
    {
        stmts.next();
    }
    for stmt in stmts {
        let Stmt::ImportFrom(import_from) = stmt else {
            break;
        };
        if import_from.level != 0 || import_from.module.as_deref() != Some("__future__") {
            break;
        }
        if import_from
            .names
            .iter()
            .any(|alias| alias.name.as_str() == "annotations")
        {
            return true;
        }
    }
    false
}

pub(crate) fn expr_head_name(mut expr: &Expr) -> Option<&ruff_python_ast::ExprName> {
    while let Expr::Attribute(attr) = expr {
        expr = &attr.value;
    }
    match expr {
        Expr::Name(name) => Some(name),
        _ => None,
    }
}

pub(crate) fn expr_head_and_attrs(
    mut expr: &Expr,
) -> Option<(&ruff_python_ast::ExprName, Vec<&str>)> {
    let mut attrs = Vec::new();
    while let Expr::Attribute(attr) = expr {
        attrs.push(attr.attr.as_str());
        expr = &attr.value;
    }
    let Expr::Name(name) = expr else {
        return None;
    };
    attrs.reverse();
    Some((name, attrs))
}

fn push_type_param_names<'a>(
    owner_scope: ScopeId,
    type_params: &'a TypeParams,
    out: &mut Vec<(ScopeId, &'a str)>,
) {
    for param in &type_params.type_params {
        let name = match param {
            TypeParam::TypeVar(tv) => tv.name.as_str(),
            TypeParam::TypeVarTuple(tvt) => tvt.name.as_str(),
            TypeParam::ParamSpec(ps) => ps.name.as_str(),
        };
        out.push((owner_scope, name));
    }
}

impl<'a> Visitor<'a> for Checker<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        self.semantic.push_node(stmt);
        rules::check_stmt(self, stmt);

        match stmt {
            Stmt::FunctionDef(func) => {
                for dec in &func.decorator_list {
                    self.visit_decorator(dec);
                }
                let tp_len = self.active_type_params.len();
                let prev_sig = self.function_signature_tp_start;
                if let Some(type_params) = &func.type_params {
                    // Visit type parameters and each parameter's annotation/default in source
                    // order while evaluating parameter defaults outside the function's PEP 695
                    // type-parameter scope.
                    push_type_param_names(
                        self.semantic.scope_id,
                        type_params,
                        &mut self.active_type_params,
                    );
                    let prev_flags = self.semantic.flags;
                    self.semantic.flags |= SemanticModelFlags::DEFERRED_TYPE_ALIAS;
                    self.visit_type_params(type_params);
                    self.semantic.flags = prev_flags;
                    self.function_signature_tp_start = Some(tp_len);
                    for param in &func.parameters {
                        if let Some(annotation) = param.annotation() {
                            self.visit_annotation(annotation);
                        }
                        if let Some(default) = param.default() {
                            let func_tps = self.active_type_params.split_off(tp_len);
                            self.function_signature_tp_start = prev_sig;
                            self.visit_expr(default);
                            self.active_type_params.extend(func_tps);
                            self.function_signature_tp_start = Some(tp_len);
                        }
                    }
                } else {
                    self.function_signature_tp_start = Some(tp_len);
                    self.visit_parameters(&func.parameters);
                }
                if let Some(returns) = &func.returns {
                    self.visit_annotation(returns);
                }
                self.function_signature_tp_start = prev_sig;
                self.visit_in_scope(func.range(), true, |checker| {
                    checker.visit_body(&func.body);
                });
                self.active_type_params.truncate(tp_len);
            }
            Stmt::TypeAlias(alias) => {
                let tp_len = self.active_type_params.len();
                let prev_flags = self.semantic.flags;
                if let Some(type_params) = &alias.type_params {
                    push_type_param_names(
                        self.semantic.scope_id,
                        type_params,
                        &mut self.active_type_params,
                    );
                    self.semantic.flags |= SemanticModelFlags::DEFERRED_TYPE_ALIAS;
                    self.visit_type_params(type_params);
                    self.semantic.flags = prev_flags;
                }
                self.visit_expr(&alias.name);
                self.semantic.flags |= SemanticModelFlags::DEFERRED_TYPE_ALIAS;
                self.visit_expr(&alias.value);
                self.semantic.flags = prev_flags;
                self.active_type_params.truncate(tp_len);
            }
            Stmt::ClassDef(cls) => {
                for dec in &cls.decorator_list {
                    self.visit_decorator(dec);
                }
                let tp_len = self.active_type_params.len();
                if let Some(type_params) = &cls.type_params {
                    push_type_param_names(
                        self.semantic.scope_id,
                        type_params,
                        &mut self.active_type_params,
                    );
                    let prev_flags = self.semantic.flags;
                    self.semantic.flags |= SemanticModelFlags::DEFERRED_TYPE_ALIAS;
                    self.visit_type_params(type_params);
                    self.semantic.flags = prev_flags;
                }
                if let Some(args) = &cls.arguments {
                    self.visit_arguments(args);
                }
                self.visit_in_scope(cls.range(), true, |checker| {
                    checker.visit_body(&cls.body);
                });
                self.active_type_params.truncate(tp_len);
            }
            Stmt::For(for_stmt) => {
                self.visit_expr(&for_stmt.iter);
                self.visit_expr(&for_stmt.target);
                self.loop_depth += 1;
                self.visit_body(&for_stmt.body);
                self.loop_depth -= 1;
                self.visit_body(&for_stmt.orelse);
            }
            Stmt::While(while_stmt) => {
                self.loop_depth += 1;
                self.visit_expr(&while_stmt.test);
                self.visit_body(&while_stmt.body);
                self.loop_depth -= 1;
                self.visit_body(&while_stmt.orelse);
            }
            _ => visitor::walk_stmt(self, stmt),
        }

        self.semantic.pop_node();
    }

    fn visit_annotation(&mut self, expr: &'a Expr) {
        let prev = self.semantic.flags;
        self.semantic.flags |= SemanticModelFlags::ANNOTATION;
        self.visit_expr(expr);
        self.semantic.flags = prev;
    }

    fn visit_pattern(&mut self, pattern: &'a Pattern) {
        visitor::walk_pattern(self, pattern);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        self.semantic.push_node(expr);
        rules::check_expr(self, expr);

        match expr {
            Expr::Call(call) => {
                rules::check_call(self, call);
                visitor::walk_expr(self, expr);
            }
            Expr::Attribute(attr) => {
                rules::check_attribute(self, attr);
                visitor::walk_expr(self, expr);
            }
            Expr::Lambda(lambda) => {
                if let Some(params) = &lambda.parameters {
                    self.visit_parameters(params);
                }
                self.visit_in_scope(lambda.range(), true, |checker| {
                    checker.visit_expr(&lambda.body);
                });
            }
            Expr::ListComp(comp) => {
                self.visit_comprehension_expr(comp.range(), &comp.generators, |c| {
                    c.visit_expr(&comp.elt);
                });
            }
            Expr::SetComp(comp) => {
                self.visit_comprehension_expr(comp.range(), &comp.generators, |c| {
                    c.visit_expr(&comp.elt);
                });
            }
            Expr::DictComp(comp) => {
                self.visit_comprehension_expr(comp.range(), &comp.generators, |c| {
                    if let Some(key) = &comp.key {
                        c.visit_expr(key);
                    }
                    c.visit_expr(&comp.value);
                });
            }
            Expr::Generator(comp) => {
                self.visit_comprehension_expr(comp.range(), &comp.generators, |c| {
                    c.visit_expr(&comp.elt);
                });
            }
            _ => visitor::walk_expr(self, expr),
        }

        self.semantic.pop_node();
    }
}
