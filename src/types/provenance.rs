use ruff_db::parsed::parsed_module;
use ruff_python_ast as ast;
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::{FxHashMap, FxHashSet};
use ty_python_core::definition::DefinitionKind;

use crate::types::facts::FileFacts;
use crate::types::provider::{
    ProbeId, ReachingDefSite, TyTypeProvider, TypeEvidence, TypeProvider, TypeUncertainty,
    same_file_definition_value,
};

const MAX_CALLER_DEPTH: usize = 6;
const MAX_CALLER_VISITS: usize = 64;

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
/// and class methods. The call index is built once per file and cached in [`FileFacts`].
pub fn prove_parameter_via_callers<'ast, P>(
    facts: &FileFacts<'_, '_, 'ast>,
    func: &'ast ast::StmtFunctionDef,
    param_use: &'ast ast::ExprName,
    mut predicate: P,
) -> CallerArgProvenance
where
    P: FnMut(&'ast ast::Expr) -> bool,
{
    let mut traversal = CallerTraversal {
        index: facts.call_index(),
        provider: facts.provider(),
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
    facts: &FileFacts<'_, '_, 'ast>,
    enclosing_func: Option<&'ast ast::StmtFunctionDef>,
    expr: &'ast ast::Expr,
    probe: ProbeId,
) -> TypeEvidence {
    let provider = facts.provider();
    // A module member can be replaced even when ty still infers its declared
    // return type. Apply the same check to direct receivers and caller arguments.
    let prove = |value: &'ast ast::Expr| {
        let evidence = provider.matches_probe(value, probe);
        if evidence.matched && provider.has_member_writes() && !intact_origin(facts, value) {
            return TypeEvidence::unmatched(
                TypeUncertainty::Unresolved,
                Vec::new(),
                None,
                Some("cannot verify the original call target".into()),
            );
        }
        evidence
    };
    let direct = prove(expr);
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
    let mut combined: Option<TypeEvidence> = None;
    let callers = prove_parameter_via_callers(facts, func, name, |arg| {
        let evidence = prove(arg);
        if !evidence.matched {
            return false;
        }
        if let Some(proof) = &mut combined {
            proof.matched_fqns.extend(evidence.matched_fqns);
            if proof.display_summary != evidence.display_summary {
                proof.display_summary = None;
            }
        } else {
            combined = Some(evidence);
        }
        true
    });
    let Some(mut proof) = combined.filter(|_| callers.proven) else {
        return direct;
    };
    proof.matched_fqns.sort_unstable();
    proof.matched_fqns.dedup();
    proof.display_summary = proof.display_summary.filter(|s| !s.is_empty());
    proof.note = Some(format!(
        "proven via {} intra-file caller(s)",
        callers.caller_count
    ));
    proof
}

/// Follow receiver chains and their same-file aliases, including an alias
/// of the constructor itself. Bound both cycles and branching definitions.
fn intact_origin<'ast>(facts: &FileFacts<'_, '_, 'ast>, value: &'ast ast::Expr) -> bool {
    let provider = facts.provider();
    let mut pending = vec![value];
    let mut visited = FxHashSet::default();
    while let Some(expr) = pending.pop() {
        // Loop-carried assignments can reach their own right-hand side.
        if !visited.insert(expr.range()) {
            continue;
        }
        if visited.len() > MAX_CALLER_VISITS {
            return false;
        }
        match expr {
            ast::Expr::Name(name) => {
                if !follow_aliases(facts, name, &visited, &mut pending) {
                    return false;
                }
            }
            ast::Expr::Call(call) => pending.push(&call.func),
            ast::Expr::Attribute(attr) => {
                if let Some(path) = provider.module_path(expr) {
                    if provider.member_written(&path) {
                        return false;
                    }
                } else {
                    let (classes, _) = provider.nominal_fqns(&attr.value);
                    if provider.method_written(&classes, attr.attr.as_str()) {
                        return false;
                    }
                    pending.push(&attr.value);
                }
            }
            ast::Expr::Subscript(sub) => pending.push(&sub.value),
            ast::Expr::If(branch) => pending.extend([branch.body.as_ref(), branch.orelse.as_ref()]),
            _ => {}
        }
    }
    true
}

fn follow_aliases<'ast>(
    facts: &FileFacts<'_, '_, 'ast>,
    name: &ast::ExprName,
    visited: &FxHashSet<TextRange>,
    pending: &mut Vec<&'ast ast::Expr>,
) -> bool {
    let provider = facts.provider();
    let db = provider.db();
    let Some(defs) = provider.model().reaching_definitions(name) else {
        return true;
    };
    let mut candidates = pending.len();
    for &def in defs.definitions() {
        let value = facts.definition_value(def);
        if value.is_some_and(|expr| visited.contains(&expr.range())) {
            continue;
        }
        candidates += 1;
        if candidates > MAX_CALLER_VISITS {
            return false;
        }
        if let Some(value) = value {
            pending.push(value);
        } else if def.file(db) == provider.program_file().file(db)
            && let DefinitionKind::ImportFrom(import) = def.kind(db)
            && import.import(facts.parsed()).level == 0
            && let Some(module) = &import.import(facts.parsed()).module
            && provider.member_written(&format!("{module}.{}", import.alias(facts.parsed()).name))
        {
            return false;
        }
    }
    true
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

pub(crate) fn has_star_or_kw_spread(args: &ast::Arguments) -> bool {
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

pub(crate) struct ModuleCallIndex<'ast> {
    top_level_functions: FxHashMap<&'ast str, &'ast ast::StmtFunctionDef>,
    direct_calls: FxHashMap<&'ast str, Vec<CallSite<'ast>>>,
    escaped_names: FxHashSet<&'ast str>,
}

impl<'ast> ModuleCallIndex<'ast> {
    pub(crate) fn build(module: &'ast ast::ModModule) -> Self {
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
    facts: &FileFacts<'_, '_, 'ast>,
    expr: &'ast ast::Expr,
) -> Option<&'ast ast::ExprCall> {
    let provider = facts.provider();
    match expr {
        ast::Expr::Call(call) => Some(call),
        ast::Expr::Name(name) => {
            let (defs, all_bindings, crosses_scope) = provider.raw_reaching_definitions(name)?;
            if !all_bindings || crosses_scope || defs.len() != 1 {
                return None;
            }
            let target_file = provider.program_file().file(provider.db());
            let val =
                same_file_definition_value(provider.db(), target_file, facts.parsed(), defs[0])?;
            val.as_call_expr()
        }
        _ => None,
    }
}

/// Checks whether the **latest** direct statement in `stmts` before `before_range` that calls
/// `receiver.<method>(...)` satisfies `pred`.
///
/// The receiver is identified by its CFG-aware reaching definitions, not by its name: a call counts
/// only when it sees exactly the definitions that reach `receiver`, and none of them can run
/// between the two (in a loop, both see a rebinding that sits between them). Every form of rebinding
/// (assignment, `del`, import, loop target, pattern capture, walrus) changes that set. A nested or
/// conditional `receiver.<method>(...)` leaves the state unknown, so it ends the proof.
pub fn has_prior_method_call<'ast, P>(
    provider: &impl TypeProvider,
    stmts: &'ast [ast::Stmt],
    receiver: &ast::ExprName,
    method_name: &str,
    before_range: TextRange,
    mut pred: P,
) -> bool
where
    P: FnMut(&'ast ast::ExprCall) -> bool,
{
    let Some(definitions) = local_definition_sites(provider, receiver) else {
        return false;
    };
    let mut matched = false;
    for stmt in stmts {
        if stmt.range().start() >= before_range.start() {
            break;
        }
        let mut finder = MethodCallFinder {
            receiver: receiver.id.as_str(),
            method_name,
            calls: Vec::new(),
        };
        finder.visit_stmt(stmt);
        let Some((last, _)) = finder.calls.split_last() else {
            continue;
        };
        let is_only_call = finder.calls.len() == 1 && direct_call(stmt) == Some(last.0);
        if is_only_call && last.0.end() > before_range.start() {
            // `model.fit(model.predict(x))` predicts first.
            break;
        }
        let between = TextRange::new(last.0.end(), before_range.start().max(last.0.end()));
        matched = is_only_call
            && !definitions
                .iter()
                .any(|site| between.contains_inclusive(site.range.start()))
            && local_definition_sites(provider, last.1).as_ref() == Some(&definitions)
            && pred(last.0);
    }
    matched
}

/// Returns the reaching definitions of `name` when they are complete and local to its scope.
fn local_definition_sites(
    provider: &impl TypeProvider,
    name: &ast::ExprName,
) -> Option<Vec<ReachingDefSite>> {
    let resolution = provider.reaching_definitions(name)?;
    (resolution.is_complete() && !resolution.crosses_scope_declaration)
        .then_some(resolution.definitions)
}

fn direct_call(stmt: &ast::Stmt) -> Option<&ast::ExprCall> {
    match stmt {
        ast::Stmt::Expr(statement) => statement.value.as_call_expr(),
        ast::Stmt::Assign(assign) => assign.value.as_call_expr(),
        ast::Stmt::AnnAssign(assign) => assign.value.as_deref()?.as_call_expr(),
        _ => None,
    }
}

/// Collects every `receiver.<method>(...)` call in a statement, outside nested definitions.
struct MethodCallFinder<'a, 'ast> {
    receiver: &'a str,
    method_name: &'a str,
    calls: Vec<(&'ast ast::ExprCall, &'ast ast::ExprName)>,
}

impl<'ast> Visitor<'ast> for MethodCallFinder<'_, 'ast> {
    fn visit_stmt(&mut self, stmt: &'ast ast::Stmt) {
        if !matches!(stmt, ast::Stmt::FunctionDef(_) | ast::Stmt::ClassDef(_)) {
            walk_stmt(self, stmt);
        }
    }

    fn visit_expr(&mut self, expr: &'ast ast::Expr) {
        if let ast::Expr::Call(call) = expr
            && let ast::Expr::Attribute(attr) = call.func.as_ref()
            && attr.attr.as_str() == self.method_name
            && let ast::Expr::Name(name) = attr.value.as_ref()
            && name.id.as_str() == self.receiver
        {
            self.calls.push((call, name));
        }
        walk_expr(self, expr);
    }
}
