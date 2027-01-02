use std::borrow::Cow;
use std::path::Path;

use ruff_python_ast::helpers::collect_import_from_member;
use ruff_python_ast::name::QualifiedName;
use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{
    self as ast, Comprehension, Expr, ExprContext, ModModule, Parameters, Pattern, PySourceType,
    PythonVersion, Stmt,
};
use ruff_python_semantic::{
    BindingFlags, BindingKind, FromImport, GeneratorKind, Import, Module, ModuleKind, ModuleSource,
    ScopeId, ScopeKind, SemanticModel, Snapshot, StarImport, SubmoduleImport,
};
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::{FxHashMap, FxHashSet};

/// Fast pre-pass collecting every non-relative top-level imported module root in a file.
#[must_use]
pub fn collect_imported_modules(suite: &[Stmt]) -> FxHashSet<&str> {
    struct ImportCollector<'a> {
        roots: FxHashSet<&'a str>,
    }

    impl<'a> StatementVisitor<'a> for ImportCollector<'a> {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            match stmt {
                Stmt::Import(import_stmt) => {
                    for alias in &import_stmt.names {
                        if let Some(root) = alias.name.as_str().split('.').next() {
                            self.roots.insert(root);
                        }
                    }
                }
                Stmt::ImportFrom(import_from) => {
                    if import_from.level == 0
                        && let Some(module) = &import_from.module
                        && let Some(root) = module.as_str().split('.').next()
                    {
                        self.roots.insert(root);
                    }
                }
                _ => walk_stmt(self, stmt),
            }
        }
    }

    let mut collector = ImportCollector {
        roots: FxHashSet::default(),
    };
    collector.visit_body(suite);
    collector.roots
}

/// Complete populated [`SemanticModel`] plus scope-map lookup for the checking pass.
pub struct SemanticBuild<'a> {
    pub semantic: SemanticModel<'a>,
    pub scope_for_range: FxHashMap<TextRange, ScopeId>,
    pub non_assign_names: FxHashSet<&'a str>,
    pub externally_rebound: FxHashMap<ScopeId, FxHashSet<Cow<'a, str>>>,
}

enum DeferredScope<'a> {
    Function {
        snapshot: Snapshot,
        body: &'a [Stmt],
    },
    Lambda {
        snapshot: Snapshot,
        body: &'a Expr,
    },
}

/// Populate a complete [`SemanticModel`] for `module` in one binding pass.
///
/// Class bodies execute immediately (matching Python semantics); function and lambda bodies are
/// deferred with full [`SemanticModel::snapshot`] context so forward module bindings resolve
/// accurately without losing enclosing AST nodes.
#[must_use]
pub fn build_semantic_model<'a>(
    module: &'a ModModule,
    path: &'a Path,
    target_version: PythonVersion,
) -> SemanticBuild<'a> {
    let module_info = Module {
        kind: if path.file_name().and_then(|n| n.to_str()) == Some("__init__.py") {
            ModuleKind::Package
        } else {
            ModuleKind::Module
        },
        source: ModuleSource::File(path),
        python_ast: &module.body,
        name: path.file_stem().and_then(|s| s.to_str()),
    };

    let semantic = SemanticModel::new(
        &[],
        &[],
        target_version,
        PySourceType::from(path),
        path,
        module_info,
    );

    let mut builder = SemanticBuilder {
        semantic,
        scope_for_range: FxHashMap::default(),
        non_assign_names: FxHashSet::default(),
        externally_rebound: FxHashMap::default(),
        deferred: Vec::new(),
    };

    builder.visit_body(&module.body);
    builder.drain_deferred();

    SemanticBuild {
        semantic: builder.semantic,
        scope_for_range: builder.scope_for_range,
        non_assign_names: builder.non_assign_names,
        externally_rebound: builder.externally_rebound,
    }
}

struct SemanticBuilder<'a> {
    semantic: SemanticModel<'a>,
    scope_for_range: FxHashMap<TextRange, ScopeId>,
    non_assign_names: FxHashSet<&'a str>,
    externally_rebound: FxHashMap<ScopeId, FxHashSet<Cow<'a, str>>>,
    deferred: Vec<DeferredScope<'a>>,
}

impl<'a> SemanticBuilder<'a> {
    fn drain_deferred(&mut self) {
        let mut cursor = 0;
        while cursor < self.deferred.len() {
            let (snapshot, body, expr) = match &self.deferred[cursor] {
                DeferredScope::Function { snapshot, body } => (*snapshot, Some(*body), None),
                DeferredScope::Lambda { snapshot, body } => (*snapshot, None, Some(*body)),
            };
            cursor += 1;

            let saved = self.semantic.snapshot();
            self.semantic.restore(snapshot);
            if let Some(stmts) = body {
                self.visit_body(stmts);
            }
            if let Some(expr) = expr {
                self.visit_expr(expr);
            }
            self.semantic.restore(saved);
        }
    }

    fn add_binding(
        &mut self,
        name: &'a str,
        range: TextRange,
        kind: BindingKind<'a>,
        flags: BindingFlags,
    ) {
        if matches!(
            kind,
            BindingKind::Argument
                | BindingKind::LoopVar
                | BindingKind::WithItemVar
                | BindingKind::BoundException
                | BindingKind::NamedExprAssignment
        ) {
            self.non_assign_names.insert(name);
        }
        let id = self.semantic.push_binding(name, range, kind, flags);
        self.semantic.current_scope_mut().add(name, id);
    }

    fn bind_import(&mut self, stmt: &'a ast::StmtImport) {
        for alias in &stmt.names {
            let full_name = alias.name.as_str();
            if let Some(root) = full_name.split('.').next() {
                self.semantic.add_module(root);
            }
            if let Some(asname) = &alias.asname {
                let qualified_name = Box::new(QualifiedName::user_defined(full_name));
                self.add_binding(
                    asname.as_str(),
                    asname.range(),
                    BindingKind::Import(Import { qualified_name }),
                    BindingFlags::EXTERNAL | BindingFlags::ALIAS,
                );
            } else if let Some((root, _)) = full_name.split_once('.') {
                let qualified_name = Box::new(QualifiedName::user_defined(full_name));
                self.add_binding(
                    root,
                    alias.name.range(),
                    BindingKind::SubmoduleImport(SubmoduleImport { qualified_name }),
                    BindingFlags::EXTERNAL,
                );
            } else {
                let qualified_name = Box::new(QualifiedName::user_defined_identifier(full_name));
                self.add_binding(
                    full_name,
                    alias.name.range(),
                    BindingKind::Import(Import { qualified_name }),
                    BindingFlags::EXTERNAL,
                );
            }
        }
    }

    fn bind_import_from(&mut self, stmt: &'a ast::StmtImportFrom) {
        if stmt.level == 0
            && let Some(module) = &stmt.module
            && let Some(root) = module.as_str().split('.').next()
        {
            self.semantic.add_module(root);
        }
        for alias in &stmt.names {
            let imported = alias.name.as_str();
            if imported == "*" {
                self.semantic
                    .current_scope_mut()
                    .add_star_import(StarImport {
                        level: stmt.level,
                        module: stmt.module.as_deref(),
                    });
                continue;
            }
            let qualified_name = Box::new(collect_import_from_member(
                stmt.level,
                stmt.module.as_deref(),
                imported,
            ));
            let (bound_name, range, flags) = if let Some(asname) = &alias.asname {
                (
                    asname.as_str(),
                    asname.range(),
                    BindingFlags::EXTERNAL | BindingFlags::ALIAS,
                )
            } else {
                (imported, alias.name.range(), BindingFlags::EXTERNAL)
            };
            self.add_binding(
                bound_name,
                range,
                BindingKind::FromImport(FromImport { qualified_name }),
                flags,
            );
        }
    }

    fn bind_target(&mut self, target: &'a Expr, kind: BindingKind<'a>) {
        match target {
            Expr::Name(name) => {
                self.add_binding(name.id.as_str(), name.range(), kind, BindingFlags::empty());
            }
            Expr::Tuple(tuple) => {
                for elt in &tuple.elts {
                    self.bind_target(elt, kind.clone());
                }
            }
            Expr::List(list) => {
                for elt in &list.elts {
                    self.bind_target(elt, kind.clone());
                }
            }
            Expr::Starred(starred) => {
                self.bind_target(&starred.value, kind);
            }
            _ => {}
        }
    }

    fn bind_parameters(&mut self, params: &'a Parameters) {
        for param in params {
            let name = param.name().as_str();
            self.add_binding(
                name,
                param.name().range(),
                BindingKind::Argument,
                BindingFlags::empty(),
            );
        }
    }

    fn visit_comprehension_expr(
        &mut self,
        range: TextRange,
        kind: GeneratorKind,
        generators: &'a [Comprehension],
        visit_elts: impl FnOnce(&mut Self),
    ) {
        if let Some(first) = generators.first() {
            self.visit_expr(&first.iter);
        }

        let is_async = generators.iter().any(|g| g.is_async);
        self.semantic
            .push_scope(ScopeKind::Generator { kind, is_async });
        let scope_id = self.semantic.scope_id;
        self.scope_for_range.insert(range, scope_id);

        for (idx, comp) in generators.iter().enumerate() {
            if idx > 0 {
                self.visit_expr(&comp.iter);
            }
            self.bind_target(&comp.target, BindingKind::LoopVar);
            self.visit_expr(&comp.target);
            for cond in &comp.ifs {
                self.visit_expr(cond);
            }
        }
        visit_elts(self);
        self.semantic.pop_scope();
    }

    fn enclosing_non_comprehension_scope(&self) -> ScopeId {
        for scope_id in self.semantic.scopes.ancestor_ids(self.semantic.scope_id) {
            if !matches!(
                self.semantic.scopes[scope_id].kind,
                ScopeKind::Generator { .. }
            ) {
                return scope_id;
            }
        }
        ScopeId::global()
    }

    fn bind_function_def(&mut self, func: &'a ast::StmtFunctionDef) {
        for dec in &func.decorator_list {
            self.visit_decorator(dec);
        }
        if let Some(type_params) = &func.type_params {
            self.visit_type_params(type_params);
        }
        self.visit_parameters(&func.parameters);
        if let Some(returns) = &func.returns {
            self.visit_annotation(returns);
        }
        self.semantic.push_scope(ScopeKind::Function(func));
        let scope_id = self.semantic.scope_id;
        self.scope_for_range.insert(func.range(), scope_id);
        self.bind_parameters(&func.parameters);
        let deferred_snapshot = self.semantic.snapshot();
        self.semantic.pop_scope();

        self.add_binding(
            func.name.as_str(),
            func.name.range(),
            BindingKind::FunctionDefinition(scope_id),
            BindingFlags::empty(),
        );
        self.deferred.push(DeferredScope::Function {
            snapshot: deferred_snapshot,
            body: &func.body,
        });
    }

    fn bind_class_def(&mut self, cls: &'a ast::StmtClassDef) {
        for dec in &cls.decorator_list {
            self.visit_decorator(dec);
        }
        if let Some(type_params) = &cls.type_params {
            self.visit_type_params(type_params);
        }
        if let Some(args) = &cls.arguments {
            self.visit_arguments(args);
        }
        self.semantic.push_scope(ScopeKind::Class(cls));
        let scope_id = self.semantic.scope_id;
        self.scope_for_range.insert(cls.range(), scope_id);
        // Python executes class bodies immediately (methods inside are deferred as FunctionDefs).
        self.visit_body(&cls.body);
        self.semantic.pop_scope();

        self.add_binding(
            cls.name.as_str(),
            cls.name.range(),
            BindingKind::ClassDefinition(scope_id),
            BindingFlags::empty(),
        );
    }

    fn bind_try_stmt(&mut self, try_stmt: &'a ast::StmtTry) {
        self.visit_body(&try_stmt.body);
        for handler in &try_stmt.handlers {
            let ast::ExceptHandler::ExceptHandler(h) = handler;
            if let Some(ty) = &h.type_ {
                self.visit_expr(ty);
            }
            let bound = h.name.as_ref().map(|name| {
                self.non_assign_names.insert(name.as_str());
                let id = self.semantic.push_binding(
                    name.as_str(),
                    name.range(),
                    BindingKind::BoundException,
                    BindingFlags::empty(),
                );
                let shadowed = self.semantic.current_scope_mut().add(name.as_str(), id);
                (name, shadowed)
            });
            self.visit_body(&h.body);
            if let Some((name, shadowed)) = bound {
                let id = self.semantic.push_binding(
                    name.as_str(),
                    name.range(),
                    BindingKind::UnboundException(shadowed),
                    BindingFlags::empty(),
                );
                self.semantic.current_scope_mut().add(name.as_str(), id);
            }
        }
        self.visit_body(&try_stmt.orelse);
        self.visit_body(&try_stmt.finalbody);
    }

    fn bind_global(&mut self, global_stmt: &'a ast::StmtGlobal) {
        let current_scope = self.semantic.scope_id;
        for name in &global_stmt.names {
            let s = name.as_str();
            // Include module-level declarations even when no binding exists yet.
            let globals = self
                .externally_rebound
                .entry(ScopeId::global())
                .or_default();
            globals.insert(Cow::Borrowed(s));
            // Ruff retains the source spelling of class-private global declarations.
            if s.starts_with("__")
                && !s.ends_with("__")
                && let Some(class) =
                    self.semantic
                        .current_scopes()
                        .find_map(|scope| match scope.kind {
                            ScopeKind::Class(cls) => Some(cls.name.trim_start_matches('_')),
                            _ => None,
                        })
                && !class.is_empty()
            {
                globals.insert(Cow::Owned(format!("_{class}{s}")));
            }
            let global_bid = self.semantic.global_scope().get(s);
            if let Some(bid) = global_bid {
                self.semantic.add_rebinding_scope(bid, current_scope);
            }
            if !current_scope.is_global() {
                self.add_binding(
                    s,
                    name.range(),
                    BindingKind::Global(global_bid),
                    BindingFlags::empty(),
                );
            }
        }
    }

    fn bind_nonlocal(&mut self, nonlocal_stmt: &'a ast::StmtNonlocal) {
        let current_scope = self.semantic.scope_id;
        for name in &nonlocal_stmt.names {
            let s = name.as_str();
            let target = self
                .semantic
                .scopes
                .ancestor_ids(current_scope)
                .skip(1)
                .find_map(|sid| {
                    let scope = &self.semantic.scopes[sid];
                    if sid.is_global() || scope.kind.is_class() {
                        return None;
                    }
                    scope.get(s).map(|bid| (sid, bid))
                });
            if let Some((target_scope, target_bid)) = target {
                self.externally_rebound
                    .entry(target_scope)
                    .or_default()
                    .insert(Cow::Borrowed(s));
                self.semantic.add_rebinding_scope(target_bid, current_scope);
                self.add_binding(
                    s,
                    name.range(),
                    BindingKind::Nonlocal(target_bid, target_scope),
                    BindingFlags::empty(),
                );
            }
        }
    }
}

impl<'a> Visitor<'a> for SemanticBuilder<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        self.semantic.push_node(stmt);

        match stmt {
            Stmt::Import(import_stmt) => self.bind_import(import_stmt),
            Stmt::ImportFrom(import_from) => self.bind_import_from(import_from),
            Stmt::Global(global_stmt) => self.bind_global(global_stmt),
            Stmt::Nonlocal(nonlocal_stmt) => self.bind_nonlocal(nonlocal_stmt),
            Stmt::Assign(assign) => {
                self.visit_expr(&assign.value);
                for target in &assign.targets {
                    self.bind_target(target, BindingKind::Assignment);
                    self.visit_expr(target);
                }
            }
            Stmt::AnnAssign(ann) => {
                if let Some(value) = &ann.value {
                    self.visit_expr(value);
                }
                self.visit_annotation(&ann.annotation);
                let kind = if ann.value.is_some() {
                    BindingKind::Assignment
                } else {
                    BindingKind::Annotation
                };
                self.bind_target(&ann.target, kind);
                self.visit_expr(&ann.target);
            }
            Stmt::AugAssign(aug) => {
                self.visit_expr(&aug.value);
                self.visit_expr(&aug.target);
                self.bind_target(&aug.target, BindingKind::Assignment);
            }
            Stmt::Delete(del_stmt) => {
                for target in &del_stmt.targets {
                    self.visit_expr(target);
                    self.bind_target(target, BindingKind::Deletion);
                }
            }
            Stmt::FunctionDef(func) => self.bind_function_def(func),
            Stmt::ClassDef(cls) => self.bind_class_def(cls),
            Stmt::TypeAlias(alias) => {
                if let Some(type_params) = &alias.type_params {
                    self.visit_type_params(type_params);
                }
                self.bind_target(&alias.name, BindingKind::Assignment);
                self.visit_expr(&alias.value);
            }
            Stmt::If(if_stmt) => {
                self.visit_expr(&if_stmt.test);
                self.semantic.push_branch();
                self.visit_body(&if_stmt.body);
                self.semantic.pop_branch();
                for clause in &if_stmt.elif_else_clauses {
                    if let Some(test) = &clause.test {
                        self.visit_expr(test);
                    }
                    self.semantic.push_branch();
                    self.visit_body(&clause.body);
                    self.semantic.pop_branch();
                }
            }
            Stmt::For(for_stmt) => {
                self.visit_expr(&for_stmt.iter);
                self.bind_target(&for_stmt.target, BindingKind::LoopVar);
                self.visit_expr(&for_stmt.target);
                self.visit_body(&for_stmt.body);
                self.visit_body(&for_stmt.orelse);
            }
            Stmt::With(with_stmt) => {
                for item in &with_stmt.items {
                    self.visit_expr(&item.context_expr);
                    if let Some(vars) = &item.optional_vars {
                        self.bind_target(vars, BindingKind::WithItemVar);
                        self.visit_expr(vars);
                    }
                }
                self.visit_body(&with_stmt.body);
            }
            Stmt::Try(try_stmt) => self.bind_try_stmt(try_stmt),
            Stmt::Match(match_stmt) => {
                self.visit_expr(&match_stmt.subject);
                for case in &match_stmt.cases {
                    self.visit_pattern(&case.pattern);
                    if let Some(guard) = &case.guard {
                        self.visit_expr(guard);
                    }
                    self.visit_body(&case.body);
                }
            }
            _ => visitor::walk_stmt(self, stmt),
        }

        self.semantic.pop_node();
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        self.semantic.push_node(expr);

        match expr {
            Expr::Name(name) => {
                if matches!(name.ctx, ExprContext::Load) {
                    let _ = self.semantic.resolve_load(name);
                }
            }
            Expr::Lambda(lambda) => {
                if let Some(params) = &lambda.parameters {
                    self.visit_parameters(params);
                }
                self.semantic.push_scope(ScopeKind::Lambda(lambda));
                let scope_id = self.semantic.scope_id;
                self.scope_for_range.insert(lambda.range(), scope_id);
                if let Some(params) = &lambda.parameters {
                    self.bind_parameters(params);
                }
                let deferred_snapshot = self.semantic.snapshot();
                self.semantic.pop_scope();
                self.deferred.push(DeferredScope::Lambda {
                    snapshot: deferred_snapshot,
                    body: &lambda.body,
                });
            }
            Expr::ListComp(comp) => {
                self.visit_comprehension_expr(
                    comp.range(),
                    GeneratorKind::ListComprehension,
                    &comp.generators,
                    |s| s.visit_expr(&comp.elt),
                );
            }
            Expr::SetComp(comp) => {
                self.visit_comprehension_expr(
                    comp.range(),
                    GeneratorKind::SetComprehension,
                    &comp.generators,
                    |s| s.visit_expr(&comp.elt),
                );
            }
            Expr::DictComp(comp) => {
                self.visit_comprehension_expr(
                    comp.range(),
                    GeneratorKind::DictComprehension,
                    &comp.generators,
                    |s| {
                        if let Some(key) = &comp.key {
                            s.visit_expr(key);
                        }
                        s.visit_expr(&comp.value);
                    },
                );
            }
            Expr::Generator(comp) => {
                self.visit_comprehension_expr(
                    comp.range(),
                    GeneratorKind::Generator,
                    &comp.generators,
                    |s| s.visit_expr(&comp.elt),
                );
            }
            Expr::Named(named) => {
                self.visit_expr(&named.value);
                let target_scope = self.enclosing_non_comprehension_scope();
                let prev_scope = self.semantic.scope_id;
                self.semantic.scope_id = target_scope;
                self.bind_target(&named.target, BindingKind::NamedExprAssignment);
                self.semantic.scope_id = prev_scope;
                self.visit_expr(&named.target);
            }
            _ => visitor::walk_expr(self, expr),
        }

        self.semantic.pop_node();
    }

    fn visit_pattern(&mut self, pattern: &'a Pattern) {
        match pattern {
            Pattern::MatchAs(p) => {
                if let Some(name) = &p.name {
                    self.add_binding(
                        name.as_str(),
                        name.range(),
                        BindingKind::Assignment,
                        BindingFlags::empty(),
                    );
                }
            }
            Pattern::MatchStar(p) => {
                if let Some(name) = &p.name {
                    self.add_binding(
                        name.as_str(),
                        name.range(),
                        BindingKind::Assignment,
                        BindingFlags::empty(),
                    );
                }
            }
            Pattern::MatchMapping(p) => {
                if let Some(rest) = p.rest() {
                    self.add_binding(
                        rest.as_str(),
                        rest.range(),
                        BindingKind::Assignment,
                        BindingFlags::empty(),
                    );
                }
            }
            _ => {}
        }
        visitor::walk_pattern(self, pattern);
    }
}
