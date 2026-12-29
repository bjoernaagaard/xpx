use std::cell::RefCell;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::helpers::map_subscript;
use ruff_python_ast::identifier::Identifier;
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::whitespace::indentation;
use ruff_python_ast::{
    Arguments, CmpOp, ExceptHandler, Expr, ExprCall, ExprFString, ExprName, ExprSubscript,
    Operator, Stmt, StmtFunctionDef, UnaryOp,
};
use ruff_python_semantic::{BindingKind, ScopeId};
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::pandas::{
    body_has_mutating_generator, call_consumes_unproven_iterable_with_frames,
    collect_pattern_names, collect_target_names, comprehension_iter_may_mutate,
    enter_non_gen_binding_cache, has_comment, helper_object_call_suspicious,
    is_ambiguous_global_star_binding, is_module_name, is_non_generator_iterable,
    is_non_pandas_numpy_module, is_safe_builtin_call, is_safe_query_arguments,
    is_scalar_literal_expr, is_sole_scope_binding, is_strict_boolean_mask_for_frame,
    is_unshadowed_builtin, pad_adjacent_identifiers, parenthesized_if_multiline,
    receiver_is_provably_dataframe_bare, slice_may_invoke_callable, target_root_name,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "optimize/repeated-mask",
    name: "repeated-mask",
    pack: Pack::Optimize,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Bind a repeated boolean mask once and reuse it across expressions.",
};

const MESSAGE: &str = "This function computes the same boolean mask or masked slice more than once. Bind the mask once and reuse it.";

struct MaskAttrContainers<'a> {
    shallow: Vec<ComparableExpr<'a>>,
    roots: Vec<&'a str>,
    non_shallow_roots: Vec<&'a str>,
}

struct TrackedMask<'a> {
    comparable: ComparableExpr<'a>,
    first_expr: &'a Expr,
    first_stmt: &'a Stmt,
    roots: FxHashSet<&'a str>,
    subscript_roots: Vec<&'a str>,
    attr_containers: MaskAttrContainers<'a>,
    occurrences: Vec<TextRange>,
    can_hoist: bool,
}

struct RepeatedMaskFinding<'a> {
    first_expr: &'a Expr,
    first_stmt: &'a Stmt,
    occurrences: Vec<TextRange>,
    can_hoist: bool,
}

fn has_candidate_mask<'a>(checker: &Checker<'a>, body: &'a [Stmt]) -> bool {
    struct CandidateMaskFinder<'a, 'b> {
        checker: &'b Checker<'a>,
        found: bool,
    }
    impl<'a> Visitor<'a> for CandidateMaskFinder<'a, '_> {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            if self.found || matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
                return;
            }
            visitor::walk_stmt(self, stmt);
        }
        fn visit_expr(&mut self, expr: &'a Expr) {
            if self.found || matches!(expr, Expr::Lambda(_)) {
                return;
            }
            match expr {
                Expr::Compare(_) => {
                    self.found = true;
                    return;
                }
                Expr::UnaryOp(u) if u.op == UnaryOp::Invert => {
                    self.found = true;
                    return;
                }
                Expr::BinOp(b)
                    if matches!(b.op, Operator::BitAnd | Operator::BitOr | Operator::BitXor) =>
                {
                    self.found = true;
                    return;
                }
                Expr::Call(call) if is_mask_call(self.checker, call) => {
                    self.found = true;
                    return;
                }
                Expr::BinOp(b) => {
                    walk_binop_leaves(b, |cur| {
                        self.visit_expr(cur);
                        !self.found
                    });
                    return;
                }
                Expr::UnaryOp(u) => {
                    self.visit_expr(peel_unary(&u.operand));
                    return;
                }
                Expr::Call(_) | Expr::Subscript(_) | Expr::Attribute(_) => {
                    let mut calls = Vec::new();
                    let mut pending = Vec::new();
                    let base = peel_postfix_chain(expr, Some(&mut calls), &mut pending);
                    if calls.iter().any(|c| is_mask_call(self.checker, c)) {
                        self.found = true;
                        return;
                    }
                    self.visit_expr(base);
                    while let Some(child) = pending.pop() {
                        if self.found {
                            return;
                        }
                        self.visit_expr(child);
                    }
                    return;
                }
                _ => {}
            }
            visitor::walk_expr(self, expr);
        }
    }
    let mut finder = CandidateMaskFinder {
        checker,
        found: false,
    };
    finder.visit_body(body);
    finder.found
}

pub fn check<'a>(checker: &mut Checker<'a>, func: &'a StmtFunctionDef) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let _non_gen_cache = enter_non_gen_binding_cache();
    let scope_id = checker.scope_id_for_range(func.range());
    let mut findings = Vec::new();
    let mut run = || {
        if has_candidate_mask(checker, &func.body)
            && !body_has_mutating_generator(checker, scope_id, &func.body)
        {
            let aliases = AliasGraph::from_body(checker, scope_id, &func.body);
            scan_suite(checker, scope_id, &aliases, &func.body, &mut findings);
        }
    };
    if let Some(sid) = scope_id {
        checker.with_eval_scope(sid, run);
    } else {
        run();
    }
    if findings.is_empty() {
        return;
    }
    findings.sort_by_key(|f| f.occurrences[0].start());

    let mut used_names = if findings.iter().any(|f| f.can_hoist) {
        collect_function_names(checker, func)
    } else {
        FxHashSet::default()
    };
    let mut next_suffix = 2usize;
    for finding in findings {
        let fix = if finding.can_hoist {
            build_fix(
                checker,
                scope_id,
                &finding,
                &mut used_names,
                &mut next_suffix,
            )
        } else {
            None
        };
        checker.report_full(&RULE, RULE.severity, finding.occurrences[0], MESSAGE, fix);
    }
}

#[derive(Default)]
struct AliasUnionFind<'a> {
    ids: FxHashMap<&'a str, usize>,
    parent: Vec<usize>,
}

impl<'a> AliasUnionFind<'a> {
    fn intern(&mut self, name: &'a str) -> usize {
        if let Some(&id) = self.ids.get(name) {
            return id;
        }
        let id = self.parent.len();
        self.ids.insert(name, id);
        self.parent.push(id);
        id
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            self.parent[x] = self.parent[self.parent[x]];
            x = self.parent[x];
        }
        x
    }

    fn union(&mut self, a: &'a str, b: &'a str) {
        if a == b {
            return;
        }
        let ra = self.intern(a);
        let rb = self.intern(b);
        let pa = self.find(ra);
        let pb = self.find(rb);
        if pa != pb {
            self.parent[pb] = pa;
        }
    }

    fn union_star(&mut self, targets: &[&'a str], sources: &[&'a str]) {
        let Some(&rep) = targets.first().or_else(|| sources.first()) else {
            return;
        };
        for &name in targets.iter().chain(sources.iter()) {
            self.union(rep, name);
        }
    }

    fn into_components(mut self) -> FxHashMap<&'a str, usize> {
        let mut component_of =
            FxHashMap::with_capacity_and_hasher(self.ids.len(), rustc_hash::FxBuildHasher);
        for (name, mut id) in self.ids {
            while self.parent[id] != id {
                self.parent[id] = self.parent[self.parent[id]];
                id = self.parent[id];
            }
            component_of.insert(name, id);
        }
        component_of
    }
}

fn peel_unary(mut expr: &Expr) -> &Expr {
    while let Expr::UnaryOp(inner) = expr {
        expr = &inner.operand;
    }
    expr
}

fn walk_binop_leaves<'a>(
    binop: &'a ruff_python_ast::ExprBinOp,
    mut f: impl FnMut(&'a Expr) -> bool,
) {
    let mut stack = vec![binop.right.as_ref(), binop.left.as_ref()];
    while let Some(cur) = stack.pop() {
        if let Expr::BinOp(inner) = cur {
            stack.push(&inner.right);
            stack.push(&inner.left);
        } else if !f(cur) {
            return;
        }
    }
}

fn peel_postfix_chain<'a>(
    mut cur: &'a Expr,
    mut calls: Option<&mut Vec<&'a ExprCall>>,
    pending: &mut Vec<&'a Expr>,
) -> &'a Expr {
    loop {
        match cur {
            Expr::Call(call) => {
                if let Some(out) = calls.as_deref_mut() {
                    out.push(call);
                }
                for kw in call.arguments.keywords.iter().rev() {
                    pending.push(&kw.value);
                }
                for arg in call.arguments.args.iter().rev() {
                    pending.push(arg);
                }
                cur = &call.func;
            }
            Expr::Subscript(sub) => {
                pending.push(&sub.slice);
                cur = &sub.value;
            }
            Expr::Attribute(attr) => cur = &attr.value,
            _ => return cur,
        }
    }
}

fn expr_contains_unknown_call<'a>(
    checker: &Checker<'a>,
    func_scope: Option<ScopeId>,
    expr: &'a Expr,
) -> bool {
    struct UnknownCallFinder<'a, 'b> {
        checker: &'b Checker<'a>,
        func_scope: Option<ScopeId>,
        found: bool,
    }
    impl<'a> Visitor<'a> for UnknownCallFinder<'a, '_> {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if self.found || matches!(expr, Expr::Lambda(_)) {
                return;
            }
            if let Expr::BinOp(b) = expr {
                walk_binop_leaves(b, |cur| {
                    self.visit_expr(cur);
                    !self.found
                });
                return;
            }
            if let Expr::UnaryOp(u) = expr {
                self.visit_expr(peel_unary(&u.operand));
                return;
            }
            if matches!(
                expr,
                Expr::Call(_) | Expr::Subscript(_) | Expr::Attribute(_)
            ) {
                let mut calls = Vec::new();
                let mut pending = Vec::new();
                let base = peel_postfix_chain(expr, Some(&mut calls), &mut pending);
                if calls.iter().any(|call| {
                    !is_readonly_call_shallow(self.checker, self.func_scope, None, call)
                        && !self
                            .checker
                            .resolves_unambiguously_to_module(&call.func, "numpy")
                        && !self
                            .checker
                            .resolves_unambiguously_to_module(&call.func, "pandas")
                }) {
                    self.found = true;
                    return;
                }
                self.visit_expr(base);
                while let Some(child) = pending.pop() {
                    if self.found {
                        return;
                    }
                    self.visit_expr(child);
                }
                return;
            }
            visitor::walk_expr(self, expr);
        }
    }
    let mut finder = UnknownCallFinder {
        checker,
        func_scope,
        found: false,
    };
    finder.visit_expr(expr);
    finder.found
}

fn collect_alias_target_names<'a>(expr: &'a Expr, out: &mut Vec<&'a str>) {
    match expr {
        Expr::Subscript(_) | Expr::Attribute(_) => {
            if let Some(root) = target_root_name(expr) {
                out.push(root);
            }
        }
        Expr::Tuple(t) => {
            for elt in &t.elts {
                collect_alias_target_names(elt, out);
            }
        }
        Expr::List(l) => {
            for elt in &l.elts {
                collect_alias_target_names(elt, out);
            }
        }
        Expr::Starred(s) => collect_alias_target_names(&s.value, out),
        _ => collect_target_names(expr, &mut |name| out.push(name)),
    }
}

#[derive(Default)]
struct ScalarContainers<'a> {
    names: FxHashSet<&'a str>,
    attrs: FxHashSet<Vec<&'a str>>,
}

impl<'a> ScalarContainers<'a> {
    fn attr_path(expr: &'a Expr) -> Option<Vec<&'a str>> {
        if !matches!(expr, Expr::Attribute(_)) || !is_shallow_attr_expr(expr) {
            return None;
        }
        let mut parts = Vec::with_capacity(5);
        let mut cur = expr;
        while let Expr::Attribute(a) = cur {
            parts.push(a.attr.as_str());
            cur = &a.value;
        }
        if let Expr::Name(n) = cur {
            parts.push(n.id.as_str());
            Some(parts)
        } else {
            None
        }
    }

    fn record_target(&mut self, target: &'a Expr) {
        match target {
            Expr::Name(n) => {
                self.names.insert(n.id.as_str());
            }
            Expr::Attribute(_) => {
                if let Some(path) = Self::attr_path(target) {
                    self.attrs.insert(path);
                }
            }
            _ => {}
        }
    }

    fn contains(&self, expr: &'a Expr) -> bool {
        match expr {
            Expr::Name(n) => self.names.contains(n.id.as_str()),
            Expr::Attribute(_) => {
                !self.attrs.is_empty()
                    && Self::attr_path(expr).is_some_and(|p| self.attrs.contains(&p))
            }
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct ClosureParamLink(u8);

impl ClosureParamLink {
    const COUPLED: u8 = 1 << 0;
    const MUTATES_PARAM: u8 = 1 << 1;
    const WRITE_IS_ATTR: u8 = 1 << 2;
    const PARAM_TO_PARAM: u8 = 1 << 3;

    fn has(self, flag: u8) -> bool {
        (self.0 & flag) != 0
    }

    fn set(&mut self, flag: u8) {
        self.0 |= flag;
    }

    fn is_active(self) -> bool {
        self.has(Self::COUPLED | Self::PARAM_TO_PARAM)
    }

    fn merge(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

#[derive(Clone)]
struct ClosureCallSite<'a> {
    callee: &'a str,
    arg_sources: Vec<&'a str>,
    first_arg_sources: Vec<&'a str>,
    rest_arg_sources: Vec<&'a str>,
    enclosing: Option<&'a str>,
    has_param: bool,
    has_attr_arg: bool,
}

#[derive(Default)]
struct LocalAlias<'a> {
    sources: Vec<&'a str>,
    has_param: bool,
    from_attr: bool,
}

type StrKeyWriteGroup<'a> = (Vec<(&'a str, &'a str)>, Vec<&'a str>);

#[derive(Default)]
struct ClosureEffects<'a> {
    return_sources: Vec<&'a str>,
    side_effects: Vec<(Vec<&'a str>, bool, Vec<&'a str>)>,
    str_key_writes: Vec<StrKeyWriteGroup<'a>>,
    param_str_keys: Vec<&'a str>,
    called_closures: Vec<&'a str>,
    called_closure_args: Vec<ClosureCallSite<'a>>,
    param_write_sources: Vec<&'a str>,
    param_write_is_attr: bool,
    param_sinks: Vec<(&'a str, bool)>,
    param_to_param: bool,
}

impl ClosureEffects<'_> {
    fn is_empty(&self) -> bool {
        self.return_sources.is_empty()
            && self.side_effects.is_empty()
            && self.str_key_writes.is_empty()
            && self.param_str_keys.is_empty()
            && self.called_closures.is_empty()
            && self.called_closure_args.is_empty()
            && self.param_write_sources.is_empty()
            && self.param_sinks.is_empty()
            && !self.param_to_param
    }

    fn extend_from(&mut self, other: Self) {
        self.return_sources.extend(other.return_sources);
        self.side_effects.extend(other.side_effects);
        self.str_key_writes.extend(other.str_key_writes);
        self.param_str_keys.extend(other.param_str_keys);
        self.called_closures.extend(other.called_closures);
        self.called_closure_args.extend(other.called_closure_args);
        self.param_write_sources.extend(other.param_write_sources);
        self.param_write_is_attr |= other.param_write_is_attr;
        self.param_sinks.extend(other.param_sinks);
        self.param_to_param |= other.param_to_param;
    }
}

#[derive(Default)]
struct PartitionedTargets<'a> {
    non_attr: Vec<&'a str>,
    attr_roots: Vec<&'a str>,
    str_key_targets: Vec<(&'a str, &'a str)>,
}

struct AliasCollector<'a, 'b> {
    checker: &'b Checker<'a>,
    func_scope: Option<ScopeId>,
    uf: AliasUnionFind<'a>,
    literal_tables: FxHashMap<&'a str, bool>,
    containers: ScalarContainers<'a>,
    local_closures: FxHashSet<&'a str>,
    visited_closures: FxHashSet<&'a str>,
    closure_effects: FxHashMap<&'a str, ClosureEffects<'a>>,
    closure_aliases: FxHashMap<&'a str, Vec<&'a str>>,
    called_closures: Vec<&'a str>,
    called_closure_args: Vec<ClosureCallSite<'a>>,
    non_attr_edges: Vec<(&'a str, &'a str)>,
    attr_write_groups: Vec<(Vec<&'a str>, Vec<&'a str>)>,
    str_key_attr_writes: Vec<StrKeyWriteGroup<'a>>,
    attr_alias_names: FxHashSet<&'a str>,
    unknown_call_names: FxHashSet<&'a str>,
    alias_edges: FxHashMap<&'a str, Vec<&'a str>>,
}

struct ClosureReturnFinder<'a, 'b> {
    checker: &'b Checker<'a>,
    func_scope: Option<ScopeId>,
    literal_tables: &'b mut FxHashMap<&'a str, bool>,
    containers: &'b ScalarContainers<'a>,
    local_closures: &'b FxHashSet<&'a str>,
    visited_closures: &'b FxHashSet<&'a str>,
    closure_effects: &'b FxHashMap<&'a str, ClosureEffects<'a>>,
    param_names: &'b FxHashSet<&'a str>,
    nonlocals: FxHashSet<&'a str>,
    local_aliases: FxHashMap<&'a str, LocalAlias<'a>>,
    effects: &'b mut ClosureEffects<'a>,
}

fn collect_nonlocal_global_names(body: &[Stmt]) -> FxHashSet<&str> {
    struct ScopeDeclScan<'a> {
        names: FxHashSet<&'a str>,
    }
    impl<'a> Visitor<'a> for ScopeDeclScan<'a> {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            match stmt {
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
                Stmt::Nonlocal(nl) => {
                    self.names
                        .extend(nl.names.iter().map(ruff_python_ast::Identifier::as_str));
                }
                Stmt::Global(gl) => {
                    self.names
                        .extend(gl.names.iter().map(ruff_python_ast::Identifier::as_str));
                }
                _ => visitor::walk_stmt(self, stmt),
            }
        }
    }
    let mut scan = ScopeDeclScan {
        names: FxHashSet::default(),
    };
    scan.visit_body(body);
    scan.names
}

impl<'a> ClosureReturnFinder<'a, '_> {
    fn collect_split(&mut self, expr: &'a Expr) -> (Vec<&'a str>, bool) {
        let mut raw = Vec::new();
        let mut collector = AliasSourceCollector {
            checker: self.checker,
            func_scope: self.func_scope,
            literal_tables: self.literal_tables,
            containers: self.containers,
            local_closures: self.local_closures,
            visited_closures: self.visited_closures,
            closure_effects: self.closure_effects,
            out: &mut raw,
        };
        collector.collect(expr);
        let mut out = Vec::with_capacity(raw.len());
        let mut has_param = false;
        for name in raw {
            let is_param = self.param_names.contains(name);
            if is_param {
                has_param = true;
            }
            if let Some(alias) = self.local_aliases.get(name) {
                has_param |= alias.has_param;
                out.extend(alias.sources.iter().copied());
            } else if !is_param {
                out.push(name);
            }
        }
        if out.len() > 1 {
            out.sort_unstable();
            out.dedup();
        }
        (out, has_param)
    }

    fn collect_filtered(&mut self, expr: &'a Expr) -> Vec<&'a str> {
        self.collect_split(expr).0
    }

    fn record_local_alias(
        &mut self,
        name: &'a str,
        sources: &[&'a str],
        (has_param, from_attr): (bool, bool),
    ) {
        if self.nonlocals.contains(name)
            || (self.param_names.contains(name) && sources.is_empty())
            || sources.len() > 8
            || (!self.local_aliases.contains_key(name) && self.local_aliases.len() >= 128)
        {
            return;
        }
        let entry = self.local_aliases.entry(name).or_default();
        entry.has_param |= has_param;
        entry.from_attr |= from_attr;
        for &src in sources {
            if entry.sources.len() < 8 && !entry.sources.contains(&src) {
                entry.sources.push(src);
            }
        }
    }

    fn is_param_or_local_param(&self, root: &str) -> bool {
        self.param_names.contains(root) || self.local_aliases.get(root).is_some_and(|a| a.has_param)
    }

    fn value_is_from_attr(&self, value: &Expr) -> bool {
        match value {
            Expr::Name(n) => self
                .local_aliases
                .get(n.id.as_str())
                .is_some_and(|a| a.from_attr),
            _ => true,
        }
    }

    fn record_writes(&mut self, targets: &'a [Expr], value: &'a Expr) {
        let (sources, has_param) = self.collect_split(value);
        if sources.is_empty() && !has_param {
            return;
        }
        let value_from_attr = self.value_is_from_attr(value);
        self.effects.return_sources.extend(sources.iter().copied());
        let mut outer_targets = Vec::new();
        let mut str_key_targets: Vec<(&'a str, &'a str)> = Vec::new();
        let mut is_attr = false;
        let mut writes_param = false;
        let mut param_attr = false;
        let mut stack: Vec<&'a Expr> = targets.iter().collect();
        while let Some(t) = stack.pop() {
            match t {
                Expr::Attribute(_) => {
                    if let Some(root) = target_root_name(t) {
                        if self.is_param_or_local_param(root) {
                            writes_param = true;
                            param_attr = true;
                        }
                        if let Some(alias) = self.local_aliases.get(root) {
                            outer_targets.extend(alias.sources.iter().copied());
                            is_attr = true;
                        } else if !self.param_names.contains(root) {
                            outer_targets.push(root);
                            is_attr = true;
                        }
                    }
                }
                Expr::Subscript(sub) => {
                    if let Some(root) = target_root_name(t) {
                        let is_direct_str_key = sub.value.is_name_expr()
                            && !AliasCollector::expr_passes_through_attr(t);
                        if self.is_param_or_local_param(root) {
                            writes_param = true;
                            let root_from_attr =
                                self.local_aliases.get(root).is_some_and(|a| a.from_attr);
                            if is_direct_str_key
                                && !root_from_attr
                                && let Expr::StringLiteral(key) = sub.slice.as_ref()
                            {
                                self.effects.param_str_keys.push(key.value.to_str());
                            } else {
                                param_attr = true;
                            }
                        }
                        if let Some(alias) = self.local_aliases.get(root) {
                            if is_direct_str_key
                                && !alias.from_attr
                                && let Expr::StringLiteral(key) = sub.slice.as_ref()
                            {
                                let k = key.value.to_str();
                                for &src in &alias.sources {
                                    str_key_targets.push((src, k));
                                }
                            } else {
                                outer_targets.extend(alias.sources.iter().copied());
                                is_attr = true;
                            }
                        } else if !self.param_names.contains(root) {
                            if is_direct_str_key
                                && let Expr::StringLiteral(key) = sub.slice.as_ref()
                            {
                                str_key_targets.push((root, key.value.to_str()));
                            } else {
                                outer_targets.push(root);
                                is_attr = true;
                            }
                        }
                    }
                }
                Expr::Name(n) => {
                    if self.nonlocals.contains(n.id.as_str()) {
                        outer_targets.push(n.id.as_str());
                    } else {
                        self.record_local_alias(
                            n.id.as_str(),
                            &sources,
                            (has_param, value_from_attr),
                        );
                    }
                }
                Expr::Tuple(tp) => stack.extend(tp.elts.iter()),
                Expr::List(ls) => stack.extend(ls.elts.iter()),
                Expr::Starred(st) => stack.push(&st.value),
                _ => {}
            }
        }
        if writes_param {
            self.effects
                .param_write_sources
                .extend(sources.iter().copied());
            self.effects.param_write_is_attr |= param_attr;
            self.effects.param_to_param |= has_param;
        }
        if has_param {
            for &root in &outer_targets {
                self.effects.param_sinks.push((root, is_attr));
            }
            for &(root, _) in &str_key_targets {
                self.effects.param_sinks.push((root, true));
            }
        }
        if !sources.is_empty() {
            if !str_key_targets.is_empty() && !outer_targets.is_empty() {
                self.effects
                    .str_key_writes
                    .push((str_key_targets, sources.clone()));
                self.effects
                    .side_effects
                    .push((outer_targets, is_attr, sources));
            } else if !str_key_targets.is_empty() {
                self.effects.str_key_writes.push((str_key_targets, sources));
            } else if !outer_targets.is_empty() {
                self.effects
                    .side_effects
                    .push((outer_targets, is_attr, sources));
            }
        }
    }

    fn record_call_mutation(
        &mut self,
        root: &'a str,
        is_attr: bool,
        (sources, has_param): (Vec<&'a str>, bool),
    ) {
        let is_attr = is_attr || self.local_aliases.get(root).is_some_and(|a| a.from_attr);
        if self.is_param_or_local_param(root) {
            self.effects
                .param_write_sources
                .extend(sources.iter().copied());
            self.effects.param_write_is_attr |= is_attr;
            self.effects.param_to_param |= has_param;
        }
        let targets: Vec<&'a str> = if let Some(alias) = self.local_aliases.get(root) {
            alias.sources.clone()
        } else if !self.param_names.contains(root) {
            vec![root]
        } else {
            return;
        };
        if has_param {
            for &t in &targets {
                self.effects.param_sinks.push((t, is_attr));
            }
        }
        if !sources.is_empty() && !targets.is_empty() {
            self.effects.side_effects.push((targets, is_attr, sources));
        }
    }

    fn visit_call_effect(&mut self, call: &'a ExprCall) {
        if let Expr::Attribute(attr) = call.func.as_ref()
            && is_container_mutator_method(attr.attr.as_str())
            && let Some(root) = target_root_name(&attr.value)
        {
            let mut sources = Vec::new();
            let mut has_param = false;
            for arg in call
                .arguments
                .args
                .iter()
                .chain(call.arguments.keywords.iter().map(|kw| &kw.value))
            {
                let (s, hp) = self.collect_split(arg);
                sources.extend(s);
                has_param |= hp;
            }
            if sources.len() > 1 {
                sources.sort_unstable();
                sources.dedup();
            }
            let is_attr = AliasCollector::expr_passes_through_attr(&attr.value);
            self.record_call_mutation(root, is_attr, (sources, has_param));
        } else if let Some(callee) = target_root_name(&call.func)
            && self.local_closures.contains(callee)
            && !self.param_names.contains(callee)
        {
            self.effects.called_closures.push(callee);
            if !call.arguments.is_empty() {
                let mut arg_sources = Vec::new();
                let mut first_arg_sources = Vec::new();
                let mut rest_arg_sources = Vec::new();
                let mut any_param = false;
                let mut has_attr_arg = false;
                for (idx, arg) in call
                    .arguments
                    .args
                    .iter()
                    .chain(call.arguments.keywords.iter().map(|kw| &kw.value))
                    .enumerate()
                {
                    let (s, hp) = self.collect_split(arg);
                    if idx == 0 {
                        first_arg_sources.extend(s.iter().copied());
                    } else {
                        rest_arg_sources.extend(s.iter().copied());
                    }
                    arg_sources.extend(s);
                    any_param |= hp;
                    has_attr_arg |= AliasCollector::expr_passes_through_attr(arg)
                        || (arg.is_name_expr() && self.value_is_from_attr(arg));
                }
                if !arg_sources.is_empty() {
                    arg_sources.sort_unstable();
                    arg_sources.dedup();
                    first_arg_sources.sort_unstable();
                    first_arg_sources.dedup();
                    rest_arg_sources.sort_unstable();
                    rest_arg_sources.dedup();
                    self.effects.called_closure_args.push(ClosureCallSite {
                        callee,
                        arg_sources,
                        first_arg_sources,
                        rest_arg_sources,
                        enclosing: None,
                        has_param: any_param,
                        has_attr_arg,
                    });
                }
            }
        } else if let Some(root) = setattr_target_root(self.checker, self.func_scope, call) {
            let split = self.collect_split(&call.arguments.args[2]);
            self.record_call_mutation(root, true, split);
        }
    }
}

impl<'a> Visitor<'a> for ClosureReturnFinder<'a, '_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::Return(ret) => {
                if let Some(val) = ret.value.as_deref() {
                    let sources = self.collect_filtered(val);
                    self.effects.return_sources.extend(sources);
                    self.visit_expr(val);
                }
            }
            Stmt::Assign(assign) => {
                self.record_writes(&assign.targets, &assign.value);
                for target in &assign.targets {
                    self.visit_expr(target);
                }
                self.visit_expr(&assign.value);
            }
            Stmt::AnnAssign(ann) => {
                if let Some(val) = ann.value.as_deref() {
                    self.record_writes(std::slice::from_ref(&ann.target), val);
                    self.visit_expr(&ann.target);
                    self.visit_expr(val);
                }
            }
            Stmt::AugAssign(aug) => {
                self.record_writes(std::slice::from_ref(&aug.target), &aug.value);
                self.visit_expr(&aug.target);
                self.visit_expr(&aug.value);
            }
            Stmt::For(for_stmt) => {
                let (sources, has_param) = self.collect_split(&for_stmt.iter);
                self.effects.return_sources.extend(sources.iter().copied());
                collect_target_names(&for_stmt.target, &mut |name| {
                    self.record_local_alias(name, &sources, (has_param, true));
                });
                visitor::walk_stmt(self, stmt);
            }
            Stmt::With(with_stmt) => {
                for item in &with_stmt.items {
                    if let Some(vars) = item.optional_vars.as_deref() {
                        let (sources, has_param) = self.collect_split(&item.context_expr);
                        self.effects.return_sources.extend(sources.iter().copied());
                        collect_target_names(vars, &mut |name| {
                            self.record_local_alias(name, &sources, (has_param, true));
                        });
                    }
                }
                visitor::walk_stmt(self, stmt);
            }
            Stmt::Match(match_stmt) => {
                let sources = self.collect_filtered(&match_stmt.subject);
                self.effects.return_sources.extend(sources);
                visitor::walk_stmt(self, stmt);
            }
            _ => visitor::walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::BinOp(b) => {
                walk_binop_leaves(b, |cur| {
                    self.visit_expr(cur);
                    true
                });
                return;
            }
            Expr::UnaryOp(u) => {
                self.visit_expr(peel_unary(&u.operand));
                return;
            }
            Expr::Named(n) => {
                self.record_writes(std::slice::from_ref(&n.target), &n.value);
            }
            Expr::Yield(y) => {
                if let Some(val) = y.value.as_deref() {
                    let sources = self.collect_filtered(val);
                    self.effects.return_sources.extend(sources);
                }
            }
            Expr::YieldFrom(yf) => {
                let sources = self.collect_filtered(&yf.value);
                self.effects.return_sources.extend(sources);
            }
            Expr::Call(_) | Expr::Subscript(_) | Expr::Attribute(_) => {
                let mut calls = Vec::new();
                let mut pending = Vec::new();
                let base = peel_postfix_chain(expr, Some(&mut calls), &mut pending);
                self.visit_expr(base);
                for call in calls.into_iter().rev() {
                    self.visit_call_effect(call);
                }
                while let Some(child) = pending.pop() {
                    self.visit_expr(child);
                }
                return;
            }
            _ => {}
        }
        visitor::walk_expr(self, expr);
    }
}

fn is_container_mutator_method(method: &str) -> bool {
    matches!(
        method,
        "append" | "extend" | "insert" | "add" | "update" | "setdefault"
    )
}

fn setattr_target_root<'a>(
    checker: &Checker<'a>,
    func_scope: Option<ScopeId>,
    call: &'a ExprCall,
) -> Option<&'a str> {
    let Expr::Name(n) = call.func.as_ref() else {
        return None;
    };
    (n.id.as_str() == "setattr"
        && is_unshadowed_builtin(checker, n, func_scope)
        && call.arguments.args.len() >= 3)
        .then(|| target_root_name(&call.arguments.args[0]))
        .flatten()
}

impl<'a> AliasCollector<'a, '_> {
    fn record_alias_edges(&mut self, targets: &[&'a str], sources: &[&'a str]) {
        let Some(&rep) = targets.first() else {
            return;
        };
        for &src in sources {
            if src != rep {
                self.alias_edges.entry(src).or_default().push(rep);
            }
        }
        for &dst in targets.iter().skip(1) {
            if dst != rep {
                self.alias_edges.entry(rep).or_default().push(dst);
            }
        }
    }

    fn extract_rebind_attr_base(value: &'a Expr) -> Option<ComparableExpr<'a>> {
        let mut cursor = value;
        loop {
            match cursor {
                Expr::Call(c)
                    if matches!(c.func.as_ref(), Expr::Attribute(_))
                        && c.arguments.args.iter().all(is_scalar_literal_expr)
                        && c.arguments
                            .keywords
                            .iter()
                            .all(|kw| is_scalar_literal_expr(&kw.value)) =>
                {
                    if let Expr::Attribute(a) = c.func.as_ref() {
                        cursor = &a.value;
                    }
                }
                Expr::Subscript(s)
                    if is_scalar_literal_expr(&s.slice) || s.slice.is_slice_expr() =>
                {
                    cursor = &s.value;
                }
                Expr::Attribute(_) if is_shallow_attr_expr(cursor) => {
                    return Some(ComparableExpr::from(cursor));
                }
                _ => return None,
            }
        }
    }

    fn expr_passes_through_attr(expr: &Expr) -> bool {
        let mut cur = expr;
        while let Expr::Subscript(sub) = cur {
            cur = &sub.value;
        }
        matches!(cur, Expr::Attribute(_))
    }

    fn record_non_attr_edges(&mut self, targets: &[&'a str], sources: &[&'a str]) {
        let Some(&rep) = targets.first().or_else(|| sources.first()) else {
            return;
        };
        for &name in targets.iter().chain(sources.iter()) {
            if name != rep {
                self.non_attr_edges.push((rep, name));
            }
        }
    }

    fn register_closure_refs(&mut self, targets: &[&'a str], sources: &[&'a str]) {
        let mut closure_srcs = Vec::new();
        for &src in sources {
            if self.local_closures.contains(src) {
                self.called_closures.push(src);
                closure_srcs.push(src);
            }
        }
        if !closure_srcs.is_empty()
            && let Some(&rep) = targets.first()
        {
            closure_srcs.sort_unstable();
            closure_srcs.dedup();
            self.local_closures.insert(rep);
            self.closure_aliases
                .entry(rep)
                .or_default()
                .extend(closure_srcs);
            for &name in targets.iter().skip(1) {
                self.local_closures.insert(name);
                if name != rep {
                    self.closure_aliases.entry(name).or_default().push(rep);
                }
            }
        }
    }

    fn link_targets_to_value(
        &mut self,
        targets: &[&'a str],
        part: PartitionedTargets<'a>,
        value: &'a Expr,
    ) {
        if targets.is_empty() {
            return;
        }
        let mut sources = Vec::new();
        self.collect_sources(value, &mut sources);
        self.register_closure_refs(targets, &sources);
        if expr_contains_unknown_call(self.checker, self.func_scope, value) {
            for &name in targets {
                self.unknown_call_names.insert(name);
            }
        }
        if !sources.is_empty() {
            self.record_alias_edges(targets, &sources);
            self.uf.union_star(targets, &sources);
            if !part.non_attr.is_empty() {
                self.record_non_attr_edges(&part.non_attr, &sources);
            }
            if !part.str_key_targets.is_empty() {
                let s = if part.attr_roots.is_empty() {
                    sources
                } else {
                    let cloned = sources.clone();
                    self.attr_write_groups.push((part.attr_roots, sources));
                    cloned
                };
                self.str_key_attr_writes.push((part.str_key_targets, s));
            } else if !part.attr_roots.is_empty() {
                self.attr_write_groups.push((part.attr_roots, sources));
            }
        }
    }

    fn collect_sources(&mut self, expr: &'a Expr, out: &mut Vec<&'a str>) {
        let mut collector = AliasSourceCollector {
            checker: self.checker,
            func_scope: self.func_scope,
            literal_tables: &mut self.literal_tables,
            containers: &self.containers,
            local_closures: &self.local_closures,
            visited_closures: &self.visited_closures,
            closure_effects: &self.closure_effects,
            out,
        };
        collector.collect(expr);
    }

    fn expr_is_attr_or_alias(&self, expr: &Expr) -> bool {
        Self::expr_passes_through_attr(expr)
            || matches!(expr, Expr::Name(n) if self.attr_alias_names.contains(n.id.as_str()))
    }

    fn record_attr_alias_targets(&mut self, targets: &'a [Expr], value: &Expr) {
        if !self.expr_is_attr_or_alias(value) {
            return;
        }
        for target in targets {
            if let Expr::Name(n) = target {
                self.attr_alias_names.insert(n.id.as_str());
            }
        }
    }

    fn partition_target_roots(
        target: &'a Expr,
        rebind_base: Option<ComparableExpr<'a>>,
        attr_aliases: &FxHashSet<&'a str>,
        out: &mut PartitionedTargets<'a>,
    ) {
        match target {
            Expr::Attribute(_) => {
                let is_rebind = rebind_base.is_some_and(|b| {
                    is_shallow_attr_expr(target) && ComparableExpr::from(target) == b
                });
                if !is_rebind && let Some(root) = target_root_name(target) {
                    out.attr_roots.push(root);
                }
            }
            Expr::Subscript(sub) => {
                if let Some(root) = target_root_name(target) {
                    let sub_value_is_attr_alias = matches!(
                        sub.value.as_ref(),
                        Expr::Name(n) if attr_aliases.contains(n.id.as_str())
                    );
                    if Self::expr_passes_through_attr(target)
                        || !sub.value.is_name_expr()
                        || sub_value_is_attr_alias
                        || !sub.slice.is_string_literal_expr()
                    {
                        out.attr_roots.push(root);
                    } else if let Expr::StringLiteral(key) = sub.slice.as_ref() {
                        out.str_key_targets.push((root, key.value.to_str()));
                    }
                }
            }
            Expr::Tuple(t) => {
                for elt in &t.elts {
                    Self::partition_target_roots(elt, rebind_base, attr_aliases, out);
                }
            }
            Expr::List(l) => {
                for elt in &l.elts {
                    Self::partition_target_roots(elt, rebind_base, attr_aliases, out);
                }
            }
            Expr::Starred(s) => {
                Self::partition_target_roots(&s.value, rebind_base, attr_aliases, out);
            }
            _ => collect_target_names(target, &mut |name| out.non_attr.push(name)),
        }
    }

    fn register_lambda_targets(
        &mut self,
        targets: &'a [Expr],
        lambda: &'a ruff_python_ast::ExprLambda,
    ) -> bool {
        let mut names = Vec::new();
        let mut other_roots = Vec::new();
        for target in targets {
            if let Expr::Name(n) = target {
                names.push(n.id.as_str());
            } else if let Some(root) = target_root_name(target) {
                other_roots.push(root);
            }
        }
        let Some(&first) = names.first().or_else(|| other_roots.first()) else {
            return false;
        };
        let mut effects = ClosureEffects::default();
        self.collect_lambda_closure_sources(first, lambda, &mut effects);
        self.local_closures.insert(first);
        self.visited_closures.insert(first);
        if !effects.is_empty() {
            self.closure_effects
                .entry(first)
                .or_default()
                .extend_from(effects);
        }
        for &dst in names.iter().chain(other_roots.iter()) {
            self.local_closures.insert(dst);
            if names.contains(&dst) {
                self.visited_closures.insert(dst);
            }
            if dst != first {
                self.closure_aliases.entry(dst).or_default().push(first);
            }
        }
        !names.is_empty()
    }

    fn link_star(&mut self, target: &'a Expr, value: &'a Expr) {
        if let Expr::Lambda(lambda) = value
            && self.register_lambda_targets(std::slice::from_ref(target), lambda)
        {
            return;
        }
        let mut targets = Vec::new();
        collect_alias_target_names(target, &mut targets);
        if is_container_expr(self.checker, self.func_scope, value, &self.containers) {
            self.containers.record_target(target);
        }
        self.record_attr_alias_targets(std::slice::from_ref(target), value);
        let rebind_base = Self::extract_rebind_attr_base(value);
        let mut part = PartitionedTargets::default();
        Self::partition_target_roots(target, rebind_base, &self.attr_alias_names, &mut part);
        self.link_targets_to_value(&targets, part, value);
    }

    fn link_target(&mut self, target: &'a Expr, value: &'a Expr) {
        // Pairwise linking for matching sequence unpacks avoids collapsing unrelated
        // variables in `x0, ..., xN = y0, ..., yN`.
        let t_elts = match target {
            Expr::Tuple(t) => Some(t.elts.as_slice()),
            Expr::List(l) => Some(l.elts.as_slice()),
            _ => None,
        };
        let v_elts = match value {
            Expr::Tuple(t) => Some(t.elts.as_slice()),
            Expr::List(l) => Some(l.elts.as_slice()),
            _ => None,
        };
        if let (Some(te), Some(ve)) = (t_elts, v_elts)
            && te.len() == ve.len()
            && !te.iter().any(Expr::is_starred_expr)
            && !ve.iter().any(Expr::is_starred_expr)
        {
            for (t, v) in te.iter().zip(ve) {
                self.link_target(t, v);
            }
            return;
        }
        self.link_star(target, value);
    }

    fn visit_call_link(&mut self, call: &'a ExprCall) {
        if let Expr::Attribute(attr) = call.func.as_ref()
            && is_container_mutator_method(attr.attr.as_str())
            && let Some(root) = target_root_name(&attr.value)
        {
            let is_container_mut = match attr.attr.as_str() {
                "append" | "extend" | "setdefault" => true,
                // `list.insert(index, value)` takes 2 positional args; `DataFrame.insert` takes 3.
                "insert" => call.arguments.args.len() == 2 && call.arguments.keywords.is_empty(),
                // `dict.update(k=v)` uses non-DataFrame keyword names; `df.update(other)` does not.
                "update" => call.arguments.keywords.iter().any(|kw| {
                    kw.arg.as_deref().is_some_and(|k| {
                        !matches!(k, "join" | "overwrite" | "filter_func" | "errors")
                    })
                }),
                _ => false,
            };
            if is_container_mut {
                self.containers.record_target(&attr.value);
            }
            let mut sources = Vec::new();
            let mut has_unknown = false;
            for arg in call
                .arguments
                .args
                .iter()
                .chain(call.arguments.keywords.iter().map(|kw| &kw.value))
            {
                if !has_unknown && expr_contains_unknown_call(self.checker, self.func_scope, arg) {
                    has_unknown = true;
                }
                self.collect_sources(arg, &mut sources);
            }
            if has_unknown {
                self.unknown_call_names.insert(root);
            }
            self.register_closure_refs(&[root], &sources);
            if !sources.is_empty() {
                self.record_alias_edges(&[root], &sources);
                self.uf.union_star(&[root], &sources);
                if self.expr_is_attr_or_alias(&attr.value) {
                    self.attr_write_groups.push((vec![root], sources));
                } else {
                    self.record_non_attr_edges(&[root], &sources);
                }
            }
        } else if let Some(callee) = target_root_name(&call.func)
            && self.local_closures.contains(callee)
        {
            self.called_closures.push(callee);
            if !call.arguments.is_empty() {
                let mut arg_sources = Vec::new();
                let mut first_arg_sources = Vec::new();
                let mut rest_arg_sources = Vec::new();
                let mut has_attr_arg = false;
                for (idx, arg) in call
                    .arguments
                    .args
                    .iter()
                    .chain(call.arguments.keywords.iter().map(|kw| &kw.value))
                    .enumerate()
                {
                    let start = arg_sources.len();
                    self.collect_sources(arg, &mut arg_sources);
                    if idx == 0 {
                        first_arg_sources.extend_from_slice(&arg_sources[start..]);
                    } else {
                        rest_arg_sources.extend_from_slice(&arg_sources[start..]);
                    }
                    has_attr_arg |= self.expr_is_attr_or_alias(arg);
                }
                if !arg_sources.is_empty() {
                    arg_sources.sort_unstable();
                    arg_sources.dedup();
                    first_arg_sources.sort_unstable();
                    first_arg_sources.dedup();
                    rest_arg_sources.sort_unstable();
                    rest_arg_sources.dedup();
                    self.called_closure_args.push(ClosureCallSite {
                        callee,
                        arg_sources,
                        first_arg_sources,
                        rest_arg_sources,
                        enclosing: None,
                        has_param: false,
                        has_attr_arg,
                    });
                }
            }
        } else if let Some(root) = setattr_target_root(self.checker, self.func_scope, call) {
            let part = PartitionedTargets {
                attr_roots: vec![root],
                ..PartitionedTargets::default()
            };
            self.link_targets_to_value(&[root], part, &call.arguments.args[2]);
        }
    }

    fn seed_param_defaults(
        &mut self,
        closure_name: &'a str,
        params: &'a ruff_python_ast::Parameters,
        effects: &mut ClosureEffects<'a>,
    ) -> FxHashMap<&'a str, LocalAlias<'a>> {
        let mut defaults = FxHashMap::default();
        for param in params.iter_non_variadic_params() {
            if let Some(default) = param.default() {
                let mut srcs = Vec::new();
                self.collect_sources(default, &mut srcs);
                if !srcs.is_empty() {
                    srcs.sort_unstable();
                    srcs.dedup();
                    effects.return_sources.extend(srcs.iter().copied());
                    // Keep wide defaults O(N): `effects.return_sources` links all sources to
                    // `closure_name` once, so references expand to the single representative.
                    let alias_sources = if srcs.len() <= 8 {
                        srcs
                    } else {
                        vec![closure_name]
                    };
                    defaults.insert(
                        param.name().as_str(),
                        LocalAlias {
                            sources: alias_sources,
                            has_param: false,
                            from_attr: !default.is_name_expr(),
                        },
                    );
                }
            }
        }
        defaults
    }

    fn collect_closure_body_sources(
        &mut self,
        func_def: &'a StmtFunctionDef,
        effects: &mut ClosureEffects<'a>,
    ) {
        let local_aliases =
            self.seed_param_defaults(func_def.name.as_str(), &func_def.parameters, effects);
        let param_names: FxHashSet<&'a str> = func_def
            .parameters
            .iter()
            .map(|p| p.name().as_str())
            .collect();
        let nonlocals = collect_nonlocal_global_names(&func_def.body);
        let mut finder = ClosureReturnFinder {
            checker: self.checker,
            func_scope: self.func_scope,
            literal_tables: &mut self.literal_tables,
            containers: &self.containers,
            local_closures: &self.local_closures,
            visited_closures: &self.visited_closures,
            closure_effects: &self.closure_effects,
            param_names: &param_names,
            nonlocals,
            local_aliases,
            effects,
        };
        finder.visit_body(&func_def.body);
    }

    fn collect_lambda_closure_sources(
        &mut self,
        closure_name: &'a str,
        lambda: &'a ruff_python_ast::ExprLambda,
        effects: &mut ClosureEffects<'a>,
    ) {
        let mut param_names: FxHashSet<&'a str> = FxHashSet::default();
        let local_aliases = if let Some(params) = &lambda.parameters {
            for param in params {
                param_names.insert(param.name().as_str());
            }
            self.seed_param_defaults(closure_name, params, effects)
        } else {
            FxHashMap::default()
        };
        let mut finder = ClosureReturnFinder {
            checker: self.checker,
            func_scope: self.func_scope,
            literal_tables: &mut self.literal_tables,
            containers: &self.containers,
            local_closures: &self.local_closures,
            visited_closures: &self.visited_closures,
            closure_effects: &self.closure_effects,
            param_names: &param_names,
            nonlocals: FxHashSet::default(),
            local_aliases,
            effects,
        };
        let ret = finder.collect_filtered(&lambda.body);
        finder.effects.return_sources.extend(ret);
        finder.visit_expr(&lambda.body);
    }

    fn enqueue_closure_sources(
        sources: &[&'a str],
        effects_map: &FxHashMap<&'a str, ClosureEffects<'a>>,
        aliases: &FxHashMap<&'a str, Vec<&'a str>>,
        work: &mut Vec<&'a str>,
    ) {
        for &src in sources {
            if effects_map.contains_key(src) || aliases.contains_key(src) {
                work.push(src);
            }
        }
    }

    fn apply_closure_effect(
        &mut self,
        cname: &'a str,
        effects: &ClosureEffects<'a>,
        effects_map: &FxHashMap<&'a str, ClosureEffects<'a>>,
        work: &mut Vec<&'a str>,
    ) -> ClosureParamLink {
        work.extend(effects.called_closures.iter().copied());
        if !effects.called_closure_args.is_empty() {
            self.called_closure_args
                .extend(
                    effects
                        .called_closure_args
                        .iter()
                        .map(|site| ClosureCallSite {
                            callee: site.callee,
                            arg_sources: site.arg_sources.clone(),
                            first_arg_sources: site.first_arg_sources.clone(),
                            rest_arg_sources: site.rest_arg_sources.clone(),
                            enclosing: site.has_param.then_some(cname),
                            has_param: site.has_param,
                            has_attr_arg: site.has_attr_arg,
                        }),
                );
        }
        if !effects.return_sources.is_empty() {
            self.record_alias_edges(&[cname], &effects.return_sources);
            self.uf.union_star(&[cname], &effects.return_sources);
            self.record_non_attr_edges(&[cname], &effects.return_sources);
            Self::enqueue_closure_sources(
                &effects.return_sources,
                effects_map,
                &self.closure_aliases,
                work,
            );
        }
        for (targets, is_attr, sources) in &effects.side_effects {
            if sources.is_empty() {
                continue;
            }
            Self::enqueue_closure_sources(sources, effects_map, &self.closure_aliases, work);
            self.record_alias_edges(targets, sources);
            self.uf.union_star(targets, sources);
            if *is_attr {
                self.attr_write_groups
                    .push((targets.clone(), sources.clone()));
            } else {
                self.record_non_attr_edges(targets, sources);
            }
        }
        for (targets, sources) in &effects.str_key_writes {
            Self::enqueue_closure_sources(sources, effects_map, &self.closure_aliases, work);
            let roots: Vec<&'a str> = targets.iter().map(|&(r, _)| r).collect();
            self.record_alias_edges(&roots, sources);
            self.uf.union_star(&roots, sources);
            self.str_key_attr_writes
                .push((targets.clone(), sources.clone()));
        }
        let mut has_coupled = false;
        if !effects.param_write_sources.is_empty() {
            has_coupled = true;
            self.record_alias_edges(&[cname], &effects.param_write_sources);
            self.uf.union_star(&[cname], &effects.param_write_sources);
            self.record_non_attr_edges(&[cname], &effects.param_write_sources);
        }
        for &(sink, is_attr) in &effects.param_sinks {
            has_coupled = true;
            self.record_alias_edges(&[sink], &[cname]);
            self.uf.union_star(&[sink], &[cname]);
            if is_attr {
                self.attr_write_groups.push((vec![sink], vec![cname]));
            } else {
                self.record_non_attr_edges(&[sink], &[cname]);
            }
        }
        let mut link = ClosureParamLink::default();
        if has_coupled {
            link.set(ClosureParamLink::COUPLED);
        }
        if !effects.param_write_sources.is_empty() || effects.param_to_param {
            link.set(ClosureParamLink::MUTATES_PARAM);
        }
        if effects.param_write_is_attr {
            link.set(ClosureParamLink::WRITE_IS_ATTR);
        }
        if effects.param_to_param {
            link.set(ClosureParamLink::PARAM_TO_PARAM);
        }
        link
    }

    fn resolve_closure_link(
        &mut self,
        start: &'a str,
        effects_map: &FxHashMap<&'a str, ClosureEffects<'a>>,
        direct: &FxHashMap<&'a str, ClosureParamLink>,
        memo: &mut FxHashMap<&'a str, ClosureParamLink>,
    ) -> ClosureParamLink {
        #[derive(Default)]
        struct Tarjan<'a> {
            index_of: FxHashMap<&'a str, usize>,
            lowlink: FxHashMap<&'a str, usize>,
            on_stack: FxHashSet<&'a str>,
            stack: Vec<&'a str>,
            dfs: Vec<(&'a str, Vec<&'a str>, usize)>,
            next_idx: usize,
        }
        impl<'a> Tarjan<'a> {
            fn push(&mut self, node: &'a str, children: Vec<&'a str>) {
                let idx = self.next_idx;
                self.next_idx += 1;
                self.index_of.insert(node, idx);
                self.lowlink.insert(node, idx);
                self.on_stack.insert(node);
                self.stack.push(node);
                self.dfs.push((node, children, 0));
            }
        }
        if let Some(&cached) = memo.get(start) {
            return cached;
        }
        let mut tj = Tarjan::default();
        tj.push(start, self.closure_children(start, effects_map));
        while let Some((node, children, pos)) = tj.dfs.last_mut() {
            let node = *node;
            if *pos < children.len() {
                let child = children[*pos];
                *pos += 1;
                if memo.contains_key(child) {
                    continue;
                }
                if let Some(&child_idx) = tj.index_of.get(child) {
                    if tj.on_stack.contains(child)
                        && let Some(lv) = tj.lowlink.get_mut(node)
                    {
                        *lv = (*lv).min(child_idx);
                    }
                } else {
                    let grand = self.closure_children(child, effects_map);
                    tj.push(child, grand);
                }
                continue;
            }
            let _ = tj.dfs.pop();
            let node_low = tj.lowlink.get(node).copied().unwrap_or(0);
            if let Some((parent, _, _)) = tj.dfs.last()
                && let Some(pl) = tj.lowlink.get_mut(*parent)
            {
                *pl = (*pl).min(node_low);
            }
            if tj.index_of.get(node).copied() == Some(node_low) {
                let mut comp = Vec::new();
                while let Some(member) = tj.stack.pop() {
                    tj.on_stack.remove(member);
                    comp.push(member);
                    if member == node {
                        break;
                    }
                }
                self.finalize_closure_scc(&comp, effects_map, direct, memo);
            }
        }
        memo.get(start).copied().unwrap_or_default()
    }

    fn finalize_closure_scc(
        &mut self,
        comp: &[&'a str],
        effects_map: &FxHashMap<&'a str, ClosureEffects<'a>>,
        direct: &FxHashMap<&'a str, ClosureParamLink>,
        memo: &mut FxHashMap<&'a str, ClosureParamLink>,
    ) {
        let mut combined = ClosureParamLink::default();
        for &member in comp {
            if let Some(&d) = direct.get(member) {
                combined.merge(d);
            }
            for child in self.closure_children(member, effects_map) {
                if let Some(&child_link) = memo.get(child) {
                    if child_link.has(ClosureParamLink::COUPLED) {
                        self.record_alias_edges(&[member], &[child]);
                        self.uf.union_star(&[member], &[child]);
                        self.record_non_attr_edges(&[member], &[child]);
                    }
                    combined.merge(child_link);
                }
            }
        }
        if combined.has(ClosureParamLink::COUPLED) && comp.len() > 1 {
            self.record_alias_edges(comp, &[]);
            self.uf.union_star(comp, &[]);
            self.record_non_attr_edges(comp, &[]);
        }
        for &member in comp {
            memo.insert(member, combined);
        }
    }

    fn closure_children(
        &self,
        node: &'a str,
        effects_map: &FxHashMap<&'a str, ClosureEffects<'a>>,
    ) -> Vec<&'a str> {
        let mut out = Vec::new();
        if let Some(aliases) = self.closure_aliases.get(node) {
            out.extend(aliases.iter().copied());
        }
        if let Some(effects) = effects_map.get(node) {
            out.extend(effects.called_closures.iter().copied());
        }
        out
    }

    fn collect_closure_param_str_keys(
        &self,
        start: &'a str,
        effects_map: &FxHashMap<&'a str, ClosureEffects<'a>>,
    ) -> Vec<&'a str> {
        let mut keys = Vec::new();
        let mut stack = vec![start];
        let mut seen: FxHashSet<&'a str> = FxHashSet::default();
        while let Some(node) = stack.pop() {
            if !seen.insert(node) {
                continue;
            }
            if let Some(effects) = effects_map.get(node) {
                keys.extend(effects.param_str_keys.iter().copied());
                stack.extend(effects.called_closures.iter().copied());
            }
            if let Some(aliases) = self.closure_aliases.get(node) {
                stack.extend(aliases.iter().copied());
            }
        }
        if keys.len() > 1 {
            keys.sort_unstable();
            keys.dedup();
        }
        keys
    }

    fn apply_called_closure_args(
        &mut self,
        effects_map: &FxHashMap<&'a str, ClosureEffects<'a>>,
        direct: &mut FxHashMap<&'a str, ClosureParamLink>,
    ) {
        let calls = std::mem::take(&mut self.called_closure_args);
        let mut memo: FxHashMap<&'a str, ClosureParamLink> = FxHashMap::default();
        let mut str_key_cache: FxHashMap<&'a str, Vec<&'a str>> = FxHashMap::default();
        let mut promoted = false;
        for site in &calls {
            let Some(host) = site.enclosing else {
                continue;
            };
            let link = self.resolve_closure_link(site.callee, effects_map, direct, &mut memo);
            if !link.is_active() {
                continue;
            }
            let write_is_attr = link.has(ClosureParamLink::WRITE_IS_ATTR)
                || (link.has(ClosureParamLink::MUTATES_PARAM) && site.has_attr_arg);
            self.record_alias_edges(&site.arg_sources, &[host]);
            self.uf.union_star(&site.arg_sources, &[host]);
            if write_is_attr {
                self.attr_write_groups
                    .push((site.arg_sources.clone(), vec![host]));
            } else {
                self.record_non_attr_edges(&site.arg_sources, &[host]);
            }
            let keys = str_key_cache
                .entry(site.callee)
                .or_insert_with(|| self.collect_closure_param_str_keys(site.callee, effects_map));
            if !keys.is_empty() {
                let targets: Vec<(&'a str, &'a str)> = site
                    .arg_sources
                    .iter()
                    .flat_map(|&r| keys.iter().map(move |&k| (r, k)))
                    .collect();
                self.str_key_attr_writes.push((targets, vec![host]));
            }
            let entry = direct.entry(host).or_default();
            entry.set(ClosureParamLink::COUPLED);
            if link.has(ClosureParamLink::MUTATES_PARAM) {
                entry.set(ClosureParamLink::MUTATES_PARAM);
            }
            if write_is_attr {
                entry.set(ClosureParamLink::WRITE_IS_ATTR);
            }
            promoted = true;
        }
        if promoted {
            memo.clear();
        }
        for site in calls {
            let link = self.resolve_closure_link(site.callee, effects_map, direct, &mut memo);
            let write_is_attr = link.has(ClosureParamLink::WRITE_IS_ATTR)
                || (link.has(ClosureParamLink::MUTATES_PARAM) && site.has_attr_arg);
            let coupled = link.has(ClosureParamLink::COUPLED);
            if coupled {
                self.record_alias_edges(&site.arg_sources, &[site.callee]);
                self.uf.union_star(&site.arg_sources, &[site.callee]);
                if write_is_attr {
                    self.attr_write_groups
                        .push((site.arg_sources.clone(), vec![site.callee]));
                } else {
                    self.record_non_attr_edges(&site.arg_sources, &[site.callee]);
                }
            }
            if link.has(ClosureParamLink::PARAM_TO_PARAM) {
                let keys = str_key_cache.entry(site.callee).or_insert_with(|| {
                    self.collect_closure_param_str_keys(site.callee, effects_map)
                });
                if !keys.is_empty() && !site.first_arg_sources.is_empty() {
                    let targets: Vec<(&'a str, &'a str)> = site
                        .first_arg_sources
                        .iter()
                        .flat_map(|&r| keys.iter().map(move |&k| (r, k)))
                        .collect();
                    let srcs = if site.rest_arg_sources.is_empty() {
                        site.arg_sources.clone()
                    } else {
                        site.rest_arg_sources.clone()
                    };
                    self.str_key_attr_writes.push((targets, srcs));
                }
                if !coupled && site.arg_sources.len() >= 2 {
                    self.record_alias_edges(&site.arg_sources, &[]);
                    self.uf.union_star(&site.arg_sources, &[]);
                }
                if write_is_attr {
                    let (lhs, rhs) = if !site.first_arg_sources.is_empty()
                        && !site.rest_arg_sources.is_empty()
                    {
                        (site.first_arg_sources, site.rest_arg_sources)
                    } else {
                        (site.arg_sources.clone(), site.arg_sources)
                    };
                    self.attr_write_groups.push((lhs, rhs));
                } else if !coupled && site.arg_sources.len() >= 2 {
                    self.record_non_attr_edges(&site.arg_sources, &[]);
                }
            }
        }
    }

    fn resolve_called_closures(&mut self) {
        if self.called_closures.is_empty() || self.closure_effects.is_empty() {
            return;
        }
        let effects_map = std::mem::take(&mut self.closure_effects);
        let mut work = std::mem::take(&mut self.called_closures);
        let mut visited: FxHashSet<&'a str> = FxHashSet::default();
        let mut direct: FxHashMap<&'a str, ClosureParamLink> = FxHashMap::default();
        while let Some(cname) = work.pop() {
            if !visited.insert(cname) {
                continue;
            }
            if let Some(aliases) = self.closure_aliases.get(cname) {
                work.extend(aliases.iter().copied());
            }
            if let Some(effects) = effects_map.get(cname) {
                let link = self.apply_closure_effect(cname, effects, &effects_map, &mut work);
                if link.is_active() {
                    direct.insert(cname, link);
                }
            }
        }
        if !direct.is_empty() && !self.called_closure_args.is_empty() {
            self.apply_called_closure_args(&effects_map, &mut direct);
        }
    }
}

fn collect_local_closure_names<'a>(body: &'a [Stmt], out: &mut FxHashSet<&'a str>) {
    struct ClosureNameScan<'a, 'b> {
        out: &'b mut FxHashSet<&'a str>,
    }
    impl<'a> Visitor<'a> for ClosureNameScan<'a, '_> {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            match stmt {
                Stmt::FunctionDef(func_def) => {
                    self.out.insert(func_def.name.as_str());
                }
                Stmt::ClassDef(_) => {}
                Stmt::Assign(assign) if matches!(assign.value.as_ref(), Expr::Lambda(_)) => {
                    for target in &assign.targets {
                        collect_target_names(target, &mut |name| {
                            self.out.insert(name);
                        });
                    }
                }
                Stmt::AnnAssign(ann)
                    if ann
                        .value
                        .as_deref()
                        .is_some_and(|v| matches!(v, Expr::Lambda(_))) =>
                {
                    collect_target_names(&ann.target, &mut |name| {
                        self.out.insert(name);
                    });
                }
                _ => visitor::walk_stmt(self, stmt),
            }
        }

        fn visit_expr(&mut self, expr: &'a Expr) {
            if let Expr::Named(named) = expr
                && matches!(named.value.as_ref(), Expr::Lambda(_))
            {
                collect_target_names(&named.target, &mut |name| {
                    self.out.insert(name);
                });
            }
            visitor::walk_expr(self, expr);
        }
    }
    let mut scan = ClosureNameScan { out };
    scan.visit_body(body);
}

impl<'a> Visitor<'a> for AliasCollector<'a, '_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if let Stmt::FunctionDef(func_def) = stmt {
            let fname = func_def.name.as_str();
            let mut effects = ClosureEffects::default();
            self.collect_closure_body_sources(func_def, &mut effects);
            self.visited_closures.insert(fname);
            if !effects.is_empty() {
                self.closure_effects
                    .entry(fname)
                    .or_default()
                    .extend_from(effects);
            }
            return;
        }
        if matches!(stmt, Stmt::ClassDef(_)) {
            return;
        }
        match stmt {
            Stmt::Assign(assign) => {
                for target in &assign.targets {
                    if let Expr::Subscript(sub) = target
                        && let Some(root) = target_root_name(&sub.value)
                    {
                        if sub.slice.is_number_literal_expr() {
                            self.containers.record_target(&sub.value);
                        }
                        let part = PartitionedTargets {
                            non_attr: vec![root],
                            ..PartitionedTargets::default()
                        };
                        self.link_targets_to_value(&[root], part, &sub.slice);
                    }
                }
                if let [only] = assign.targets.as_slice() {
                    self.link_target(only, &assign.value);
                } else {
                    let registered_lambda = matches!(
                        assign.value.as_ref(),
                        Expr::Lambda(lambda) if self.register_lambda_targets(&assign.targets, lambda)
                    );
                    if registered_lambda && assign.targets.iter().all(Expr::is_name_expr) {
                        // All targets are plain names already linked via `register_lambda_targets`.
                    } else {
                        // Collect shared RHS sources once for chained assignments (`a = b = ... = rhs`)
                        // so N targets sharing an N-name RHS stay O(N).
                        let is_cont = is_container_expr(
                            self.checker,
                            self.func_scope,
                            &assign.value,
                            &self.containers,
                        );
                        let rebind_base = Self::extract_rebind_attr_base(&assign.value);
                        self.record_attr_alias_targets(&assign.targets, &assign.value);
                        let mut targets = Vec::new();
                        let mut part = PartitionedTargets::default();
                        for target in &assign.targets {
                            if registered_lambda && target.is_name_expr() {
                                continue;
                            }
                            collect_alias_target_names(target, &mut targets);
                            if is_cont {
                                self.containers.record_target(target);
                            }
                            Self::partition_target_roots(
                                target,
                                rebind_base,
                                &self.attr_alias_names,
                                &mut part,
                            );
                        }
                        self.link_targets_to_value(&targets, part, &assign.value);
                    }
                }
            }
            Stmt::AnnAssign(ann) => {
                if let Some(value) = ann.value.as_deref() {
                    self.link_target(&ann.target, value);
                }
            }
            Stmt::AugAssign(aug) => self.link_target(&aug.target, &aug.value),
            // Loop iterables yield elements, so always star-union target names with iter sources.
            Stmt::For(for_stmt) => self.link_star(&for_stmt.target, &for_stmt.iter),
            Stmt::With(with_stmt) => {
                for item in &with_stmt.items {
                    if let Some(vars) = item.optional_vars.as_deref() {
                        self.link_star(vars, &item.context_expr);
                    }
                }
            }
            Stmt::Match(match_stmt) => {
                let mut targets = Vec::new();
                for case in &match_stmt.cases {
                    collect_pattern_names(&case.pattern, &mut |name| targets.push(name));
                }
                let part = PartitionedTargets {
                    non_attr: targets.clone(),
                    ..PartitionedTargets::default()
                };
                self.link_targets_to_value(&targets, part, &match_stmt.subject);
            }
            _ => {}
        }
        visitor::walk_stmt(self, stmt);
    }

    fn visit_comprehension(&mut self, comp: &'a ruff_python_ast::Comprehension) {
        self.link_star(&comp.target, &comp.iter);
        visitor::walk_comprehension(self, comp);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if matches!(expr, Expr::Lambda(_)) {
            return;
        }
        match expr {
            Expr::BinOp(b) => {
                walk_binop_leaves(b, |cur| {
                    self.visit_expr(cur);
                    true
                });
                return;
            }
            Expr::UnaryOp(u) => {
                self.visit_expr(peel_unary(&u.operand));
                return;
            }
            Expr::Named(n) => self.link_target(&n.target, &n.value),
            Expr::Call(_) | Expr::Subscript(_) | Expr::Attribute(_) => {
                let mut calls = Vec::new();
                let mut pending = Vec::new();
                let base = peel_postfix_chain(expr, Some(&mut calls), &mut pending);
                self.visit_expr(base);
                for call in calls.into_iter().rev() {
                    self.visit_call_link(call);
                }
                while let Some(child) = pending.pop() {
                    self.visit_expr(child);
                }
                return;
            }
            _ => {}
        }
        visitor::walk_expr(self, expr);
    }
}

/// Function-wide O(V) Disjoint-Set alias graph mapping each variable to its precomputed
/// connected-component ID so alias lookups are O(1) and survive barriers and nested blocks.
#[derive(Default)]
struct AliasGraph<'a> {
    component_of: FxHashMap<&'a str, usize>,
    non_attr_component_of: FxHashMap<&'a str, usize>,
    literal_tables: RefCell<FxHashMap<&'a str, bool>>,
    containers: ScalarContainers<'a>,
    same_root_attr_aliases: FxHashSet<&'a str>,
    same_root_str_key_aliases: FxHashMap<usize, FxHashSet<&'a str>>,
    unknown_call_names: FxHashSet<&'a str>,
    unknown_call_components: FxHashSet<usize>,
}

type SameRootAliasSummary<'a> = (
    FxHashSet<&'a str>,
    FxHashMap<&'a str, usize>,
    FxHashMap<usize, FxHashSet<&'a str>>,
);

impl<'a> AliasGraph<'a> {
    fn compute_same_root_attr_aliases(
        non_attr_edges: &[(&'a str, &'a str)],
        attr_write_groups: &[(Vec<&'a str>, Vec<&'a str>)],
        str_key_attr_writes: &[StrKeyWriteGroup<'a>],
    ) -> SameRootAliasSummary<'a> {
        if attr_write_groups.is_empty() && str_key_attr_writes.is_empty() {
            return (
                FxHashSet::default(),
                FxHashMap::default(),
                FxHashMap::default(),
            );
        }
        let mut uf = AliasUnionFind::default();
        for &(a, b) in non_attr_edges {
            uf.union(a, b);
        }
        let mut str_key_aliases: FxHashMap<usize, FxHashSet<&'a str>> = FxHashMap::default();
        for (targets, sources) in str_key_attr_writes {
            let mut src_comps: FxHashSet<usize> = FxHashSet::default();
            for &src in sources {
                let sid = uf.intern(src);
                src_comps.insert(uf.find(sid));
            }
            for &(root, key) in targets {
                let root_id = uf.intern(root);
                let rc = uf.find(root_id);
                if src_comps.contains(&rc) {
                    str_key_aliases.entry(rc).or_default().insert(key);
                }
            }
        }
        let non_attr_component_of = if str_key_aliases.is_empty() {
            FxHashMap::default()
        } else {
            let mut map =
                FxHashMap::with_capacity_and_hasher(uf.ids.len(), rustc_hash::FxBuildHasher);
            let names: Vec<(&'a str, usize)> = uf.ids.iter().map(|(&k, &v)| (k, v)).collect();
            for (name, id) in names {
                let comp = uf.find(id);
                if str_key_aliases.contains_key(&comp) {
                    map.insert(name, comp);
                }
            }
            map
        };
        if attr_write_groups.is_empty() {
            return (FxHashSet::default(), non_attr_component_of, str_key_aliases);
        }
        let mut attr_written_comps: FxHashSet<usize> = FxHashSet::default();
        let mut flagged_comps: FxHashSet<usize> = FxHashSet::default();
        for (attr_roots, sources) in attr_write_groups {
            let mut is_flagged = false;
            let mut target_comps: FxHashSet<usize> = FxHashSet::default();
            for &root in attr_roots {
                let id = uf.intern(root);
                let rc = uf.find(id);
                if flagged_comps.contains(&rc) || !target_comps.insert(rc) {
                    is_flagged = true;
                }
            }
            for &src in sources {
                let id = uf.intern(src);
                let sc = uf.find(id);
                if flagged_comps.contains(&sc)
                    || target_comps.contains(&sc)
                    || attr_written_comps.contains(&sc)
                {
                    is_flagged = true;
                }
            }
            uf.union_star(attr_roots, sources);
            if let Some(&first) = attr_roots.first() {
                let fid = uf.intern(first);
                let merged = uf.find(fid);
                attr_written_comps.insert(merged);
                if is_flagged {
                    flagged_comps.insert(merged);
                }
            }
        }
        if flagged_comps.is_empty() {
            return (FxHashSet::default(), non_attr_component_of, str_key_aliases);
        }
        let final_flagged: FxHashSet<usize> =
            flagged_comps.into_iter().map(|c| uf.find(c)).collect();
        let same_root = uf
            .into_components()
            .into_iter()
            .filter_map(|(name, comp)| final_flagged.contains(&comp).then_some(name))
            .collect();
        (same_root, non_attr_component_of, str_key_aliases)
    }

    fn from_body(checker: &Checker<'a>, func_scope: Option<ScopeId>, body: &'a [Stmt]) -> Self {
        let mut local_closures = FxHashSet::default();
        collect_local_closure_names(body, &mut local_closures);
        let mut collector = AliasCollector {
            checker,
            func_scope,
            uf: AliasUnionFind::default(),
            literal_tables: FxHashMap::default(),
            containers: ScalarContainers::default(),
            local_closures,
            visited_closures: FxHashSet::default(),
            closure_effects: FxHashMap::default(),
            closure_aliases: FxHashMap::default(),
            called_closures: Vec::new(),
            called_closure_args: Vec::new(),
            non_attr_edges: Vec::new(),
            attr_write_groups: Vec::new(),
            str_key_attr_writes: Vec::new(),
            attr_alias_names: FxHashSet::default(),
            unknown_call_names: FxHashSet::default(),
            alias_edges: FxHashMap::default(),
        };
        collector.visit_body(body);
        // Link captured return and side-effect sources only for closures that were actually called
        // or referenced, so an unused nested `def` mentioning two frames never merges them.
        collector.resolve_called_closures();
        let mut queue: Vec<&'a str> = collector.unknown_call_names.iter().copied().collect();
        while let Some(name) = queue.pop() {
            if let Some(nexts) = collector.alias_edges.get(name) {
                for &next in nexts {
                    if collector.unknown_call_names.insert(next) {
                        queue.push(next);
                    }
                }
            }
        }
        let (same_root_attr_aliases, non_attr_component_of, same_root_str_key_aliases) =
            Self::compute_same_root_attr_aliases(
                &collector.non_attr_edges,
                &collector.attr_write_groups,
                &collector.str_key_attr_writes,
            );
        let component_of = collector.uf.into_components();
        let unknown_call_components = collector
            .unknown_call_names
            .iter()
            .filter_map(|name| component_of.get(name).copied())
            .collect();
        Self {
            component_of,
            non_attr_component_of,
            literal_tables: RefCell::new(collector.literal_tables),
            containers: collector.containers,
            same_root_attr_aliases,
            same_root_str_key_aliases,
            unknown_call_names: collector.unknown_call_names,
            unknown_call_components,
        }
    }

    fn has_same_root_str_key(&self, root: &str, key: &str) -> bool {
        self.non_attr_component_of
            .get(root)
            .and_then(|comp| self.same_root_str_key_aliases.get(comp))
            .is_some_and(|keys| keys.contains(key))
    }

    fn component(&self, name: &str) -> Option<usize> {
        self.component_of.get(name).copied()
    }

    fn is_literal_table(&self, checker: &Checker<'a>, expr: &'a Expr) -> bool {
        let mut cache = self.literal_tables.borrow_mut();
        is_literal_table_cached(checker, expr, &mut cache)
    }
}

#[derive(Default)]
struct BlockState<'a> {
    epoch: u64,
    active: Vec<Option<TrackedMask<'a>>>,
    by_expr: FxHashMap<ComparableExpr<'a>, usize>,
    by_root: FxHashMap<&'a str, FxHashSet<usize>>,
    by_component: FxHashMap<usize, FxHashSet<usize>>,
    by_multi_comp: FxHashMap<usize, FxHashSet<usize>>,
    by_attr_container: FxHashMap<ComparableExpr<'a>, FxHashSet<usize>>,
    by_attr_container_root: FxHashMap<&'a str, FxHashSet<usize>>,
    by_non_shallow_attr_root: FxHashMap<&'a str, FxHashSet<usize>>,
    by_attr_container_comp: FxHashMap<usize, FxHashSet<usize>>,
    by_attr_multi_comp: FxHashMap<usize, FxHashSet<usize>>,
    fresh_containers: FxHashSet<&'a str>,
    fresh_scalars: FxHashSet<&'a str>,
    mask_indexed_frames: FxHashSet<&'a str>,
}

impl<'a> BlockState<'a> {
    fn is_exempt_frame_receiver(&self, checker: &Checker<'_>, expr: &Expr) -> bool {
        if let Expr::Name(n) = expr
            && self.mask_indexed_frames.contains(n.id.as_str())
        {
            return true;
        }
        receiver_is_provably_dataframe_bare(checker, expr)
    }

    fn index_mask_roots(
        &mut self,
        idx: usize,
        roots: &FxHashSet<&'a str>,
        attr_containers: &MaskAttrContainers<'a>,
        aliases: &AliasGraph<'a>,
    ) {
        self.epoch += 1;
        let mut seen_comp: FxHashSet<usize> = FxHashSet::default();
        for &root in roots {
            self.by_root.entry(root).or_default().insert(idx);
            if let Some(comp) = aliases.component(root) {
                self.by_component.entry(comp).or_default().insert(idx);
                if !seen_comp.insert(comp) {
                    self.by_multi_comp.entry(comp).or_default().insert(idx);
                }
            }
        }
        for &container in &attr_containers.shallow {
            self.by_attr_container
                .entry(container)
                .or_default()
                .insert(idx);
        }
        for &root in &attr_containers.non_shallow_roots {
            self.by_non_shallow_attr_root
                .entry(root)
                .or_default()
                .insert(idx);
        }
        let mut seen_attr_comp: FxHashSet<usize> = FxHashSet::default();
        for &root in &attr_containers.roots {
            self.by_attr_container_root
                .entry(root)
                .or_default()
                .insert(idx);
            if let Some(comp) = aliases.component(root) {
                self.by_attr_container_comp
                    .entry(comp)
                    .or_default()
                    .insert(idx);
                if !seen_attr_comp.insert(comp) {
                    self.by_attr_multi_comp.entry(comp).or_default().insert(idx);
                }
            }
        }
    }

    fn flush_active(&mut self, findings: &mut Vec<RepeatedMaskFinding<'a>>) {
        self.epoch += 1;
        for entry in self.active.drain(..).flatten() {
            push_if_repeated(entry, findings);
        }
        self.by_expr.clear();
        self.by_root.clear();
        self.by_component.clear();
        self.by_multi_comp.clear();
        self.by_attr_container.clear();
        self.by_attr_container_root.clear();
        self.by_non_shallow_attr_root.clear();
        self.by_attr_container_comp.clear();
        self.by_attr_multi_comp.clear();
    }

    fn reset_all(&mut self, findings: &mut Vec<RepeatedMaskFinding<'a>>) {
        self.flush_active(findings);
        self.fresh_containers.clear();
        self.fresh_scalars.clear();
        self.mask_indexed_frames.clear();
    }
}

fn scan_suite<'a>(
    checker: &Checker<'a>,
    func_scope: Option<ScopeId>,
    aliases: &AliasGraph<'a>,
    suite: &'a [Stmt],
    findings: &mut Vec<RepeatedMaskFinding<'a>>,
) {
    let mut state = BlockState::default();

    for stmt in suite {
        match stmt {
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {
                // Nested functions/classes are visited separately by Checker, and their decorators
                // or class bodies may alias or mutate locals.
                state.reset_all(findings);
            }
            Stmt::If(if_stmt) => {
                let mut tracker =
                    BlockTracker::new(checker, func_scope, aliases, stmt, &mut state, findings);
                tracker.scan_condition(&if_stmt.test);
                state.reset_all(findings);
                scan_suite(checker, func_scope, aliases, &if_stmt.body, findings);
                for clause in &if_stmt.elif_else_clauses {
                    scan_suite(checker, func_scope, aliases, &clause.body, findings);
                }
            }
            Stmt::For(for_stmt) => {
                let mut tracker =
                    BlockTracker::new(checker, func_scope, aliases, stmt, &mut state, findings);
                tracker.scan_expr(&for_stmt.iter);
                state.reset_all(findings);
                scan_suite(checker, func_scope, aliases, &for_stmt.body, findings);
                scan_suite(checker, func_scope, aliases, &for_stmt.orelse, findings);
            }
            Stmt::While(while_stmt) => {
                state.reset_all(findings);
                scan_suite(checker, func_scope, aliases, &while_stmt.body, findings);
                scan_suite(checker, func_scope, aliases, &while_stmt.orelse, findings);
            }
            Stmt::With(with_stmt) => {
                state.reset_all(findings);
                scan_suite(checker, func_scope, aliases, &with_stmt.body, findings);
            }
            Stmt::Try(try_stmt) => {
                state.reset_all(findings);
                scan_suite(checker, func_scope, aliases, &try_stmt.body, findings);
                for handler in &try_stmt.handlers {
                    let ExceptHandler::ExceptHandler(h) = handler;
                    scan_suite(checker, func_scope, aliases, &h.body, findings);
                }
                scan_suite(checker, func_scope, aliases, &try_stmt.orelse, findings);
                scan_suite(checker, func_scope, aliases, &try_stmt.finalbody, findings);
            }
            Stmt::Match(match_stmt) => {
                state.reset_all(findings);
                for case in &match_stmt.cases {
                    scan_suite(checker, func_scope, aliases, &case.body, findings);
                }
            }
            _ => {
                let mut tracker =
                    BlockTracker::new(checker, func_scope, aliases, stmt, &mut state, findings);
                tracker.scan_simple_stmt(stmt);
            }
        }
    }

    state.flush_active(findings);
}

#[derive(Clone, Copy)]
enum ChainStep<'a> {
    Call(&'a ExprCall, &'a ruff_python_ast::ExprAttribute),
    DirectCall(&'a ExprCall),
    Subscript(&'a ExprSubscript),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MaskUse {
    /// Consumed immediately as a subscript mask, scalar/copying reduction receiver, or `NumPy`
    /// mask argument; the mask object's identity cannot escape.
    Consumed,
    /// Mask value whose identity or buffer view may escape into variables, containers, or returns.
    Escaping,
}

struct BlockTracker<'a, 'b> {
    checker: &'b Checker<'a>,
    func_scope: Option<ScopeId>,
    aliases: &'b AliasGraph<'a>,
    current_stmt: &'a Stmt,
    state: &'b mut BlockState<'a>,
    findings: &'b mut Vec<RepeatedMaskFinding<'a>>,
    call_mutates_cache: FxHashMap<TextRange, bool>,
    stmt_had_effect: bool,
    in_debug_fstring: bool,
}

impl<'a, 'b> BlockTracker<'a, 'b> {
    fn new(
        checker: &'b Checker<'a>,
        func_scope: Option<ScopeId>,
        aliases: &'b AliasGraph<'a>,
        current_stmt: &'a Stmt,
        state: &'b mut BlockState<'a>,
        findings: &'b mut Vec<RepeatedMaskFinding<'a>>,
    ) -> Self {
        Self {
            checker,
            func_scope,
            aliases,
            current_stmt,
            state,
            findings,
            call_mutates_cache: FxHashMap::default(),
            stmt_had_effect: false,
            in_debug_fstring: false,
        }
    }

    fn flush_all(&mut self) {
        self.stmt_had_effect = true;
        self.call_mutates_cache.clear();
        self.state.flush_active(self.findings);
    }

    fn reset_all(&mut self) {
        self.stmt_had_effect = true;
        self.call_mutates_cache.clear();
        self.state.reset_all(self.findings);
    }

    fn invalidate_name(&mut self, name: &str) {
        self.state.epoch += 1;
        self.call_mutates_cache.clear();
        self.state.mask_indexed_frames.remove(name);
        let Some(indices) = self.state.by_root.remove(name) else {
            return;
        };
        let mut sorted: Vec<usize> = indices.into_iter().collect();
        sorted.sort_unstable();
        for idx in sorted {
            if let Some(entry) = self.state.active[idx].take() {
                self.state.by_expr.remove(&entry.comparable);
                for &root in &entry.roots {
                    if let Some(set) = self.state.by_root.get_mut(root) {
                        set.remove(&idx);
                        if set.is_empty() {
                            self.state.by_root.remove(root);
                        }
                    }
                    if let Some(comp) = self.aliases.component(root) {
                        if let Some(set) = self.state.by_component.get_mut(&comp) {
                            set.remove(&idx);
                            if set.is_empty() {
                                self.state.by_component.remove(&comp);
                            }
                        }
                        if let Some(set) = self.state.by_multi_comp.get_mut(&comp) {
                            set.remove(&idx);
                            if set.is_empty() {
                                self.state.by_multi_comp.remove(&comp);
                            }
                        }
                    }
                }
                for &container in &entry.attr_containers.shallow {
                    if let Some(set) = self.state.by_attr_container.get_mut(&container) {
                        set.remove(&idx);
                        if set.is_empty() {
                            self.state.by_attr_container.remove(&container);
                        }
                    }
                }
                for &root in &entry.attr_containers.non_shallow_roots {
                    if let Some(set) = self.state.by_non_shallow_attr_root.get_mut(root) {
                        set.remove(&idx);
                        if set.is_empty() {
                            self.state.by_non_shallow_attr_root.remove(root);
                        }
                    }
                }
                for &root in &entry.attr_containers.roots {
                    if let Some(set) = self.state.by_attr_container_root.get_mut(root) {
                        set.remove(&idx);
                        if set.is_empty() {
                            self.state.by_attr_container_root.remove(root);
                        }
                    }
                    if let Some(comp) = self.aliases.component(root) {
                        if let Some(set) = self.state.by_attr_container_comp.get_mut(&comp) {
                            set.remove(&idx);
                            if set.is_empty() {
                                self.state.by_attr_container_comp.remove(&comp);
                            }
                        }
                        if let Some(set) = self.state.by_attr_multi_comp.get_mut(&comp) {
                            set.remove(&idx);
                            if set.is_empty() {
                                self.state.by_attr_multi_comp.remove(&comp);
                            }
                        }
                    }
                }
                push_if_repeated(entry, self.findings);
            }
        }
    }

    fn flush_other_active(&mut self, keep: &ComparableExpr<'a>) {
        self.call_mutates_cache.clear();
        let mut kept: Option<TrackedMask<'a>> = None;
        for entry in self.state.active.drain(..).flatten() {
            if &entry.comparable == keep {
                kept = Some(entry);
            } else {
                push_if_repeated(entry, self.findings);
            }
        }
        self.state.by_expr.clear();
        self.state.by_root.clear();
        self.state.by_component.clear();
        self.state.by_multi_comp.clear();
        self.state.by_attr_container.clear();
        self.state.by_attr_container_root.clear();
        self.state.by_non_shallow_attr_root.clear();
        self.state.by_attr_container_comp.clear();
        self.state.by_attr_multi_comp.clear();
        self.state.epoch += 1;
        self.state.fresh_containers.clear();
        self.state.fresh_scalars.clear();
        if let Some(entry) = kept {
            self.state
                .index_mask_roots(0, &entry.roots, &entry.attr_containers, self.aliases);
            self.state.by_expr.insert(entry.comparable, 0);
            self.state.active.push(Some(entry));
        }
    }

    fn record_mask(&mut self, expr: &'a Expr, mask_use: MaskUse) {
        if exceeds_mask_depth(expr, 256) {
            self.reset_all();
            return;
        }
        let comparable = ComparableExpr::from(expr);
        let consumes_iter = mask_may_consume_iterator(
            self.checker,
            self.func_scope,
            Some(&self.state.mask_indexed_frames),
            expr,
        );
        if consumes_iter {
            // Iterating an unproven iterable (e.g. `.isin(g)`) may mutate operands of other
            // active masks, while still allowing repeated `.isin(allowed)` to report without fix.
            // Run this before purity/empty-root returns so impure `.isin` args still flush.
            self.stmt_had_effect = true;
            self.flush_other_active(&comparable);
        }
        if !is_pure_repeatable_mask(self.checker, self.func_scope, expr)
            || is_provably_scalar_mask(self.checker, expr)
        {
            return;
        }
        let roots = collect_expr_names(expr);
        if roots.is_empty() {
            return;
        }
        // Hoisting an iterator-consuming mask requires provable DataFrame/iterable evidence
        // rather than heuristic `mask_indexed_frames` (a masked `pd.Series` can still hold a
        // one-shot iterator in an object cell).
        let hoist_consumes_iter =
            consumes_iter || mask_may_consume_iterator(self.checker, self.func_scope, None, expr);
        let hoistable_use = mask_use == MaskUse::Consumed
            && !self.in_debug_fstring
            && !matches!(self.current_stmt, Stmt::Assert(_))
            && !hoist_consumes_iter;
        if let Some(&idx) = self.state.by_expr.get(&comparable)
            && let Some(existing) = self.state.active[idx].as_mut()
        {
            existing.occurrences.push(expr.range());
            if !hoistable_use {
                existing.can_hoist = false;
            }
        } else {
            self.call_mutates_cache.clear();
            let idx = self.state.active.len();
            let attr_containers = collect_mask_attr_containers(expr);
            self.state
                .index_mask_roots(idx, &roots, &attr_containers, self.aliases);
            let subscript_roots = collect_string_subscript_roots(expr);
            self.state.active.push(Some(TrackedMask {
                comparable,
                first_expr: expr,
                first_stmt: self.current_stmt,
                roots,
                subscript_roots,
                attr_containers,
                occurrences: vec![expr.range()],
                can_hoist: !self.stmt_had_effect && hoistable_use,
            }));
            self.state.by_expr.insert(comparable, idx);
        }
    }

    fn scan_simple_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::Assign(assign) => {
                self.scan_expr(&assign.value);
                if assign.targets.len() == 1 {
                    self.apply_write_target(&assign.targets[0], Some(&assign.value));
                } else {
                    self.escape_containers_in(&assign.value);
                    for target in &assign.targets {
                        self.apply_write_target(target, None);
                    }
                }
            }
            Stmt::AnnAssign(ann) => {
                if let Some(value) = ann.value.as_deref() {
                    self.scan_expr(value);
                    self.apply_write_target(&ann.target, Some(value));
                } else {
                    self.scan_aug_assign_target_exprs(&ann.target);
                }
            }
            Stmt::AugAssign(aug) => {
                self.scan_aug_assign_target_exprs(&aug.target);
                self.scan_expr(&aug.value);
                self.apply_aug_assign_invalidation(&aug.target, &aug.value);
            }
            Stmt::Expr(expr_stmt) => self.scan_expr(&expr_stmt.value),
            Stmt::Return(ret) => {
                if let Some(value) = ret.value.as_deref() {
                    self.scan_expr(value);
                }
                self.flush_all();
            }
            Stmt::Assert(assert_stmt) => {
                self.scan_condition(&assert_stmt.test);
                if let Some(msg) = assert_stmt.msg.as_deref()
                    && self.expr_mutates(msg)
                {
                    self.reset_all();
                }
            }
            Stmt::Delete(del) => {
                for target in &del.targets {
                    self.apply_mutating_target(target);
                }
            }
            Stmt::Raise(raise) => {
                if let Some(exc) = raise.exc.as_deref() {
                    self.scan_expr(exc);
                }
                if let Some(cause) = raise.cause.as_deref() {
                    self.scan_expr(cause);
                }
                self.flush_all();
            }
            Stmt::Pass(_) => {}
            _ => {
                self.reset_all();
            }
        }
    }

    fn apply_write_target(&mut self, target: &'a Expr, value: Option<&'a Expr>) {
        match target {
            Expr::Name(name) => {
                let id = name.id.as_str();
                // Any name rebinding inside a statement (e.g. `x, d[(x > 0).sum()] = vals`) means
                // later masks in the same statement cannot safely hoist above the statement.
                self.stmt_had_effect = true;
                self.invalidate_name(id);
                if value
                    .is_some_and(|v| is_fresh_container_literal(self.checker, self.func_scope, v))
                {
                    self.state.fresh_containers.insert(id);
                    self.state.fresh_scalars.remove(id);
                } else if value.is_some_and(is_scalar_literal_expr) {
                    self.state.fresh_scalars.insert(id);
                    self.state.fresh_containers.remove(id);
                } else {
                    self.state.fresh_containers.remove(id);
                    self.state.fresh_scalars.remove(id);
                    if let Some(val) = value {
                        self.escape_containers_in(val);
                    }
                }
            }
            Expr::Tuple(t) => self.apply_sequence_unpack_target(&t.elts, value),
            Expr::List(l) => self.apply_sequence_unpack_target(&l.elts, value),
            Expr::Starred(s) => {
                if let Some(val) = value {
                    self.escape_containers_in(val);
                }
                self.apply_write_target(&s.value, None);
            }
            _ => {
                if let Some(val) = value {
                    self.escape_containers_in(val);
                }
                self.apply_mutating_target(target);
            }
        }
    }

    fn apply_sequence_unpack_target(&mut self, targets: &'a [Expr], value: Option<&'a Expr>) {
        if let Some(val) = value {
            self.escape_containers_in(val);
        }
        let val_elts = match value {
            Some(Expr::Tuple(t)) => Some(t.elts.as_slice()),
            Some(Expr::List(l)) => Some(l.elts.as_slice()),
            _ => None,
        };
        if let Some(elts) = val_elts
            && elts.len() == targets.len()
            && !targets.iter().any(Expr::is_starred_expr)
            && !elts.iter().any(Expr::is_starred_expr)
        {
            for (target, rhs) in targets.iter().zip(elts) {
                self.apply_write_target(target, Some(rhs));
            }
        } else {
            self.reset_all();
            for elt in targets {
                self.apply_write_target(elt, None);
            }
        }
    }

    fn scan_aug_assign_target_exprs(&mut self, target: &'a Expr) {
        match target {
            Expr::Subscript(sub) => {
                self.scan_expr(&sub.value);
                self.scan_subscript_indices(sub);
            }
            Expr::Attribute(attr) => {
                self.scan_expr(&attr.value);
            }
            _ => {}
        }
    }

    fn apply_aug_assign_invalidation(&mut self, target: &'a Expr, value: &'a Expr) {
        if let Expr::Name(name) = target
            && self.state.fresh_scalars.contains(name.id.as_str())
        {
            self.stmt_had_effect = true;
            self.invalidate_name(name.id.as_str());
            if !is_scalar_literal_expr(value) {
                self.state.fresh_scalars.remove(name.id.as_str());
            }
            return;
        }
        self.reset_all();
    }

    fn apply_mutating_target(&mut self, target: &'a Expr) {
        match target {
            Expr::Name(name) => {
                let id = name.id.as_str();
                self.stmt_had_effect = true;
                self.invalidate_name(id);
                self.state.fresh_containers.remove(id);
                self.state.fresh_scalars.remove(id);
            }
            Expr::Subscript(sub) => {
                self.scan_expr(&sub.value);
                self.scan_subscript_indices(sub);
                if !sub.slice.is_slice_expr()
                    && let Expr::Name(name) = sub.value.as_ref()
                    && self.state.fresh_containers.contains(name.id.as_str())
                {
                    self.stmt_had_effect = true;
                    self.invalidate_name(name.id.as_str());
                } else {
                    self.reset_all();
                }
            }
            Expr::Attribute(attr) => {
                self.scan_expr(&attr.value);
                self.reset_all();
            }
            _ => {
                self.reset_all();
            }
        }
    }

    fn escape_containers_in(&mut self, expr: &Expr) {
        for name in collect_expr_names(expr) {
            self.state.fresh_containers.remove(name);
        }
    }

    fn expr_mutates(&self, expr: &'a Expr) -> bool {
        expr_may_mutate_with_state(
            self.checker,
            self.func_scope,
            Some((self.state, self.aliases, None)),
            expr,
        )
    }

    fn expr_mutates_mask(&self, expr: &'a Expr) -> bool {
        if exceeds_mask_depth(expr, 256) {
            return true;
        }
        let exclude = live_mask_idx(self.state, expr);
        expr_mutates_mask_inner(
            self.checker,
            self.func_scope,
            Some((&*self.state, self.aliases, exclude)),
            expr,
        )
    }

    fn scan_condition(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Compare(_) => self.scan_expr(expr),
            Expr::BoolOp(b) => {
                if let Some(first) = b.values.first() {
                    self.scan_condition(first);
                }
                if b.values.iter().skip(1).any(|v| self.expr_mutates(v)) {
                    self.reset_all();
                }
            }
            Expr::UnaryOp(u) if u.op == UnaryOp::Not => self.scan_condition(&u.operand),
            _ => self.scan_expr(expr),
        }
    }

    fn scan_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Subscript(sub) => self.scan_subscript(sub),
            Expr::Call(call) => self.scan_call(expr, call),
            Expr::BinOp(b)
                if matches!(b.op, Operator::BitAnd | Operator::BitOr | Operator::BitXor) =>
            {
                if is_bitwise_mask_expr(self.checker, expr) {
                    if self.expr_mutates_mask(expr) {
                        self.scan_mutating_bitwise_leaves(expr);
                    } else {
                        self.record_mask(expr, MaskUse::Escaping);
                    }
                } else {
                    self.scan_non_mask_bitwise(b);
                }
            }
            Expr::UnaryOp(u) if u.op == UnaryOp::Invert => self.scan_invert(expr, u),
            Expr::BinOp(b) => {
                // Only peel non-bitwise BinOp chains so nested bitwise masks (`((x > 0) & (y > 0)) * x`)
                // still reach the bitwise mask arm intact.
                let mut stack = vec![b.right.as_ref(), b.left.as_ref()];
                while let Some(cur) = stack.pop() {
                    if let Expr::BinOp(inner) = cur
                        && !matches!(
                            inner.op,
                            Operator::BitAnd | Operator::BitOr | Operator::BitXor
                        )
                    {
                        stack.push(&inner.right);
                        stack.push(&inner.left);
                    } else {
                        self.scan_expr(cur);
                    }
                }
            }
            Expr::UnaryOp(u) => {
                // Stop before `~` so `-(~(x > 0))` still reaches `scan_invert`.
                let mut cur: &'a Expr = &u.operand;
                while let Expr::UnaryOp(inner) = cur
                    && inner.op != UnaryOp::Invert
                {
                    cur = &inner.operand;
                }
                self.scan_expr(cur);
            }
            Expr::Compare(c) => self.scan_compare(c),
            Expr::Attribute(a) => {
                let mut cur: &'a Expr = &a.value;
                while let Expr::Attribute(inner) = cur {
                    cur = &inner.value;
                }
                self.scan_expr(cur);
            }
            Expr::List(l) => self.scan_exprs(&l.elts),
            Expr::Tuple(t) => self.scan_exprs(&t.elts),
            Expr::Set(s) => self.scan_exprs(&s.elts),
            Expr::Dict(d) => {
                for item in &d.items {
                    if let Some(key) = &item.key {
                        self.scan_expr(key);
                    }
                    self.scan_expr(&item.value);
                    if item.key.is_none()
                        && !is_non_generator_iterable(self.checker, self.func_scope, &item.value)
                    {
                        self.reset_all();
                    }
                }
            }
            Expr::Starred(s) => {
                self.scan_expr(&s.value);
                if !is_non_generator_iterable(self.checker, self.func_scope, &s.value) {
                    self.reset_all();
                }
            }
            Expr::Slice(s) => {
                for bound in [&s.lower, &s.upper, &s.step].into_iter().flatten() {
                    self.scan_expr(bound);
                }
            }
            Expr::FString(fstr) => self.scan_fstring(fstr),
            Expr::TString(tstr) => self.scan_tstring(tstr),
            Expr::Named(n) => {
                self.stmt_had_effect = true;
                self.scan_expr(&n.value);
                self.apply_write_target(&n.target, Some(&n.value));
            }
            Expr::If(ternary) => {
                self.scan_condition(&ternary.test);
                if self.expr_mutates(&ternary.body) || self.expr_mutates(&ternary.orelse) {
                    self.reset_all();
                }
            }
            Expr::BoolOp(bool_op) => {
                if let Some(first) = bool_op.values.first() {
                    self.scan_expr(first);
                }
                if bool_op.values.iter().skip(1).any(|v| self.expr_mutates(v)) {
                    self.reset_all();
                }
            }
            Expr::Lambda(lambda) => {
                if let Some(params) = &lambda.parameters {
                    for param in params.iter_non_variadic_params() {
                        if let Some(default) = param.default() {
                            self.scan_expr(default);
                        }
                    }
                }
            }
            Expr::ListComp(_) | Expr::SetComp(_) | Expr::DictComp(_) | Expr::Generator(_) => {
                if self.expr_mutates(expr) {
                    self.reset_all();
                }
            }
            Expr::Await(_) | Expr::Yield(_) | Expr::YieldFrom(_) => {
                self.reset_all();
            }
            _ => {}
        }
    }

    fn scan_invert(&mut self, expr: &'a Expr, unary: &'a ruff_python_ast::ExprUnaryOp) {
        if contains_mask_leaf(self.checker, &unary.operand) {
            if self.expr_mutates_mask(expr) {
                self.scan_mutating_bitwise_leaves(&unary.operand);
            } else {
                self.record_mask(expr, MaskUse::Escaping);
            }
            return;
        }
        let mut cursor: &'a Expr = &unary.operand;
        while let Expr::UnaryOp(inner) = cursor
            && inner.op == UnaryOp::Invert
        {
            cursor = &inner.operand;
        }
        self.scan_expr(cursor);
    }

    fn scan_compare(&mut self, compare: &'a ruff_python_ast::ExprCompare) {
        for operand in compare.operands.iter().take(2) {
            self.scan_expr(operand);
        }
        let consumes_iter =
            compare
                .ops
                .iter()
                .zip(compare.operands.iter().skip(1))
                .any(|(op, rhs)| {
                    matches!(op, CmpOp::In | CmpOp::NotIn)
                        && !is_non_generator_iterable(self.checker, self.func_scope, rhs)
                });
        if consumes_iter
            || compare
                .operands
                .iter()
                .skip(2)
                .any(|op| self.expr_mutates(op))
        {
            self.reset_all();
        }
    }

    fn scan_non_mask_bitwise(&mut self, binop: &'a ruff_python_ast::ExprBinOp) {
        let mut stack: Vec<&'a Expr> = vec![&binop.right, &binop.left];
        while let Some(node) = stack.pop() {
            if let Expr::BinOp(child) = node
                && matches!(
                    child.op,
                    Operator::BitAnd | Operator::BitOr | Operator::BitXor
                )
            {
                stack.push(&child.right);
                stack.push(&child.left);
            } else {
                self.scan_expr(node);
            }
        }
    }

    fn scan_exprs(&mut self, exprs: &'a [Expr]) {
        for elt in exprs {
            self.scan_expr(elt);
        }
    }

    fn scan_fstring(&mut self, fstr: &'a ExprFString) {
        for part in fstr.value.f_strings() {
            self.scan_interpolated_elements(&part.elements);
        }
    }

    fn scan_tstring(&mut self, tstr: &'a ruff_python_ast::ExprTString) {
        // Template strings expose interpolation expression text at runtime (`.expression`),
        // so hoisting a mask inside any t-string interpolation changes observable metadata.
        let prev = self.in_debug_fstring;
        self.in_debug_fstring = true;
        for part in &tstr.value {
            self.scan_interpolated_elements(&part.elements);
        }
        self.in_debug_fstring = prev;
    }

    fn scan_interpolated_elements(
        &mut self,
        elements: &'a ruff_python_ast::InterpolatedStringElements,
    ) {
        for interp in elements.interpolations() {
            let prev = self.in_debug_fstring;
            self.in_debug_fstring |= interp.debug_text.is_some();
            self.scan_expr(&interp.expression);
            if let Some(spec) = &interp.format_spec {
                self.scan_interpolated_elements(&spec.elements);
            }
            self.in_debug_fstring = prev;
        }
    }

    fn is_plain_chain_call(&self, call: &'a ExprCall, expr: &'a Expr) -> bool {
        !is_mask_call(self.checker, call)
            && !is_boolean_mask_expr(self.checker, expr)
            && !is_mask_consuming_numpy_call(self.checker, call)
            && !matches!(
                call.func.as_ref(),
                Expr::Attribute(a) if is_boolean_mask_expr(self.checker, &a.value)
            )
    }

    fn finish_direct_call_step(&mut self, call: &'a ExprCall) {
        self.scan_call_args(&call.arguments);
        if !is_readonly_call_shallow(
            self.checker,
            self.func_scope,
            Some(&self.state.mask_indexed_frames),
            call,
        ) || call_takes_active_root(
            self.checker,
            self.func_scope,
            call,
            self.state,
            self.aliases,
            None,
        ) {
            self.reset_all();
        }
    }

    fn scan_subscript(&mut self, sub: &'a ExprSubscript) {
        let chainable = match sub.value.as_ref() {
            Expr::Subscript(_) => true,
            Expr::Attribute(attr) => matches!(
                attr.value.as_ref(),
                Expr::Subscript(_) | Expr::Call(_) | Expr::Attribute(_)
            ),
            Expr::Call(inner) => self.is_plain_chain_call(inner, &sub.value),
            _ => false,
        };
        if chainable {
            self.scan_plain_chain(ChainStep::Subscript(sub));
            return;
        }
        self.scan_expr(&sub.value);
        self.scan_subscript_indices(sub);
    }

    fn scan_subscript_indices(&mut self, sub: &'a ExprSubscript) {
        if self.aliases.is_literal_table(self.checker, &sub.value) {
            self.scan_expr(&sub.slice);
            return;
        }
        let is_heuristic_container = self.aliases.containers.contains(&sub.value);
        let is_loc = matches!(
            sub.value.as_ref(),
            Expr::Attribute(attr) if attr.attr.as_str() == "loc"
        );
        if let Expr::Tuple(tuple) = sub.slice.as_ref()
            && tuple.elts.len() >= 2
        {
            let value_root = target_root_name(&sub.value);
            let mut saw_callable = false;
            for (idx, sel) in tuple.elts.iter().enumerate() {
                let can_be_mask = (is_loc && idx == 0)
                    || !is_heuristic_container
                    || value_root.is_some_and(|root| expr_references_name(sel, root));
                if can_be_mask
                    && is_boolean_mask_expr(self.checker, sel)
                    && !self.expr_mutates_mask(sel)
                {
                    if is_loc
                        && idx == 0
                        && let Expr::Attribute(attr) = sub.value.as_ref()
                        && let Expr::Name(n) = attr.value.as_ref()
                        && is_strict_boolean_mask_for_frame(self.checker, sel, n.id.as_str())
                    {
                        self.state.mask_indexed_frames.insert(n.id.as_str());
                        self.state.epoch += 1;
                    }
                    self.record_mask(sel, MaskUse::Consumed);
                } else if slice_may_invoke_callable(self.checker, self.func_scope, sel) {
                    saw_callable = true;
                    self.reset_all();
                } else {
                    self.scan_expr(sel);
                }
            }
            if saw_callable {
                // Python evaluates all tuple selectors before `__getitem__` invokes a callable
                // selector, so masks recorded in later selectors cannot survive the subscript.
                self.reset_all();
            }
            return;
        }
        let treat_as_row_mask = !is_heuristic_container
            || target_root_name(&sub.value)
                .is_some_and(|root| expr_references_name(&sub.slice, root));
        if treat_as_row_mask
            && is_boolean_mask_expr(self.checker, &sub.slice)
            && !self.expr_mutates_mask(&sub.slice)
        {
            if let Expr::Name(n) = sub.value.as_ref()
                && is_strict_boolean_mask_for_frame(self.checker, &sub.slice, n.id.as_str())
            {
                self.state.mask_indexed_frames.insert(n.id.as_str());
                self.state.epoch += 1;
            }
            self.record_mask(&sub.slice, MaskUse::Consumed);
        } else if slice_may_invoke_callable(self.checker, self.func_scope, &sub.slice) {
            self.reset_all();
        } else {
            self.scan_expr(&sub.slice);
        }
    }

    fn scan_mutating_bitwise_leaves(&mut self, expr: &'a Expr) {
        let mut stack: Vec<&'a Expr> = vec![expr];
        while let Some(node) = stack.pop() {
            match node {
                Expr::BinOp(b)
                    if matches!(b.op, Operator::BitAnd | Operator::BitOr | Operator::BitXor) =>
                {
                    stack.push(&b.right);
                    stack.push(&b.left);
                }
                Expr::UnaryOp(u) if u.op == UnaryOp::Invert => stack.push(&u.operand),
                _ => self.scan_expr(node),
            }
        }
    }

    fn is_peelable_method_link(&self, call: &'a ExprCall) -> bool {
        let Expr::Attribute(attr) = call.func.as_ref() else {
            return false;
        };
        is_mask_call(self.checker, call)
            || is_readonly_method_shallow(
                self.checker,
                self.func_scope,
                Some(&self.state.mask_indexed_frames),
                call,
                attr,
            )
    }

    fn base_hits_active_receiver(&self, base: &'a Expr) -> bool {
        !self.state.by_root.is_empty()
            && (receiver_hits_attr_container(self.checker, base, self.state, self.aliases, None)
                || receiver_hits_wrapper(
                    self.checker,
                    self.func_scope,
                    base,
                    self.state,
                    self.aliases,
                    None,
                ))
    }

    fn link_takes_active_with_cached_base(
        &self,
        link: &'a ExprCall,
        base: &'a Expr,
        cached: &mut Option<(u64, bool)>,
    ) -> bool {
        if self.state.by_root.is_empty() {
            return false;
        }
        let Expr::Attribute(attr) = link.func.as_ref() else {
            return false;
        };
        if is_module_name(self.checker, &attr.value)
            || (attr.attr.as_str() == "join" && attr.value.is_string_literal_expr())
        {
            return false;
        }
        let base_hits = match *cached {
            Some((ep, hits)) if ep == self.state.epoch => hits,
            _ => {
                let hits = self.base_hits_active_receiver(base);
                *cached = Some((self.state.epoch, hits));
                hits
            }
        };
        base_hits || call_args_take_active_root(link, attr, self.state, self.aliases, None)
    }

    fn scan_mutating_mask_call_chain(&mut self, call: &'a ExprCall) {
        let mut links: Vec<(&'a Expr, &'a ExprCall)> = Vec::new();
        let mut cursor_expr: Option<&'a Expr> = None;
        let mut cur_call = call;
        while let Expr::Attribute(attr) = cur_call.func.as_ref() {
            if let Some(expr) = cursor_expr {
                links.push((expr, cur_call));
            }
            match attr.value.as_ref() {
                Expr::Call(inner) if self.is_peelable_method_link(inner) => {
                    cursor_expr = Some(attr.value.as_ref());
                    cur_call = inner;
                }
                base => {
                    links.reverse();
                    let check_state = Some((&*self.state, self.aliases, None));
                    let mut cached_base = None;
                    let mut prefix_len = 0usize;
                    if !expr_may_mutate_with_state(self.checker, self.func_scope, check_state, base)
                    {
                        while prefix_len < links.len() {
                            let (_, link) = links[prefix_len];
                            let args_mut = link
                                .arguments
                                .args
                                .iter()
                                .chain(link.arguments.keywords.iter().map(|kw| &kw.value))
                                .any(|a| {
                                    expr_may_mutate_with_state(
                                        self.checker,
                                        self.func_scope,
                                        check_state,
                                        a,
                                    )
                                });
                            if args_mut
                                || !is_readonly_call_shallow(
                                    self.checker,
                                    self.func_scope,
                                    Some(&self.state.mask_indexed_frames),
                                    link,
                                )
                                || self.link_takes_active_with_cached_base(
                                    link,
                                    base,
                                    &mut cached_base,
                                )
                            {
                                break;
                            }
                            prefix_len += 1;
                        }
                    }
                    if prefix_len > 0 {
                        self.scan_expr(links[prefix_len - 1].0);
                    } else {
                        self.scan_expr(base);
                    }
                    for &(_, link) in &links[prefix_len..] {
                        self.scan_call_args(&link.arguments);
                        if !is_readonly_call_shallow(
                            self.checker,
                            self.func_scope,
                            Some(&self.state.mask_indexed_frames),
                            link,
                        ) || self.link_takes_active_with_cached_base(
                            link,
                            base,
                            &mut cached_base,
                        ) {
                            self.reset_all();
                        }
                    }
                    self.scan_call_args(&call.arguments);
                    if !is_readonly_call_shallow(
                        self.checker,
                        self.func_scope,
                        Some(&self.state.mask_indexed_frames),
                        call,
                    ) || self.link_takes_active_with_cached_base(call, base, &mut cached_base)
                    {
                        self.reset_all();
                    }
                    return;
                }
            }
        }
    }

    fn check_mask_call_mutates(
        &mut self,
        call: &'a ExprCall,
        exclude: Option<usize>,
    ) -> (bool, bool) {
        if exclude.is_none() && self.call_mutates_cache.get(&call.range()) == Some(&true) {
            return (true, false);
        }
        let check_state = Some((&*self.state, self.aliases, exclude));
        let cache = exclude.is_none().then_some(&mut self.call_mutates_cache);
        let mut check = MutationCheck::new(self.checker, self.func_scope, check_state, cache);
        let mut args_mut = false;
        for a in call
            .arguments
            .args
            .iter()
            .chain(call.arguments.keywords.iter().map(|kw| &kw.value))
        {
            if check.check_root(a) {
                args_mut = true;
                break;
            }
        }
        let recv_mut = !args_mut
            && matches!(
                call.func.as_ref(),
                Expr::Attribute(attr) if check.check_root(&attr.value)
            );
        (args_mut, recv_mut)
    }

    fn scan_call(&mut self, expr: &'a Expr, call: &'a ExprCall) {
        if is_mask_call(self.checker, call) {
            let exclude = live_mask_idx(self.state, expr);
            let (args_mutate, receiver_mutates) = self.check_mask_call_mutates(call, exclude);
            if !args_mutate
                && !receiver_mutates
                && !call_takes_active_root(
                    self.checker,
                    self.func_scope,
                    call,
                    self.state,
                    self.aliases,
                    exclude,
                )
            {
                self.record_mask(expr, MaskUse::Escaping);
                return;
            }
            if receiver_mutates
                && let Expr::Attribute(attr) = call.func.as_ref()
                && let Expr::Call(inner) = attr.value.as_ref()
                && self.is_peelable_method_link(inner)
            {
                self.scan_mutating_mask_call_chain(call);
                return;
            }
        }

        // Direct method call on a boolean mask: only scalar/copying reductions consume the mask
        // without exposing its identity or returning a mutable view (`to_numpy` / `astype` escape).
        if let Expr::Attribute(attr) = call.func.as_ref()
            && is_boolean_mask_expr(self.checker, &attr.value)
            && is_readonly_method_shallow(
                self.checker,
                self.func_scope,
                Some(&self.state.mask_indexed_frames),
                call,
                attr,
            )
            && !call_takes_active_root(
                self.checker,
                self.func_scope,
                call,
                self.state,
                self.aliases,
                live_mask_idx(self.state, &attr.value),
            )
        {
            if !self.expr_mutates_mask(&attr.value) {
                let mask_use = if is_consuming_mask_reduction(attr.attr.as_str()) {
                    MaskUse::Consumed
                } else {
                    MaskUse::Escaping
                };
                self.record_mask(&attr.value, mask_use);
                self.scan_call_args(&call.arguments);
                return;
            }
            if let Expr::Call(inner) = attr.value.as_ref()
                && self.is_peelable_method_link(inner)
            {
                self.scan_mutating_mask_call_chain(call);
                return;
            }
        }

        // `np.where(mask, ...)` / `np.count_nonzero(mask)` / `np.nonzero(mask)`.
        if self.try_scan_numpy_mask_call(call) {
            return;
        }

        if let Expr::Attribute(attr) = call.func.as_ref()
            && match attr.value.as_ref() {
                Expr::Call(inner) => self.is_plain_chain_call(inner, &attr.value),
                Expr::Subscript(sub) => matches!(
                    sub.value.as_ref(),
                    Expr::Call(_) | Expr::Subscript(_) | Expr::Attribute(_)
                ),
                Expr::Attribute(inner) => {
                    matches!(inner.value.as_ref(), Expr::Call(_) | Expr::Subscript(_))
                }
                _ => false,
            }
        {
            self.scan_plain_chain(ChainStep::Call(call, attr));
            return;
        }

        if matches!(call.func.as_ref(), Expr::Call(_) | Expr::Subscript(_)) {
            self.scan_plain_chain(ChainStep::DirectCall(call));
            return;
        }

        self.scan_expr(&call.func);
        if let Some(container_name) =
            fresh_container_append_name(call, &self.state.fresh_containers)
        {
            self.scan_call_args(&call.arguments);
            self.stmt_had_effect = true;
            self.invalidate_name(container_name);
            for arg in &call.arguments.args {
                self.escape_containers_in(arg);
            }
            for kw in &call.arguments.keywords {
                self.escape_containers_in(&kw.value);
            }
            return;
        }
        self.finish_direct_call_step(call);
    }

    fn try_scan_numpy_mask_call(&mut self, call: &'a ExprCall) -> bool {
        if !is_mask_consuming_numpy_call(self.checker, call) {
            return false;
        }
        let Some(first_arg) = call.arguments.args.first() else {
            return false;
        };
        if !is_boolean_mask_expr(self.checker, first_arg) || self.expr_mutates_mask(first_arg) {
            return false;
        }
        self.scan_expr(&call.func);
        self.record_mask(first_arg, MaskUse::Consumed);
        for arg in call.arguments.args.iter().skip(1) {
            self.scan_expr(arg);
        }
        for kw in &call.arguments.keywords {
            self.scan_expr(&kw.value);
        }
        if !is_readonly_call_shallow(
            self.checker,
            self.func_scope,
            Some(&self.state.mask_indexed_frames),
            call,
        ) {
            self.reset_all();
        }
        true
    }

    fn cached_plain_chain_receiver_hits(
        &self,
        recv: &'a Expr,
        saw_row_mask: bool,
        cached_attr: &mut Option<(u64, bool)>,
        cached_wrapper: &mut Option<(u64, bool)>,
    ) -> bool {
        let wrapper_hits = match *cached_wrapper {
            Some((ep, hits)) if ep == self.state.epoch => hits,
            _ => {
                let hits = receiver_hits_wrapper(
                    self.checker,
                    self.func_scope,
                    recv,
                    self.state,
                    self.aliases,
                    None,
                );
                *cached_wrapper = Some((self.state.epoch, hits));
                hits
            }
        };
        if wrapper_hits {
            return true;
        }
        if saw_row_mask {
            return false;
        }
        match *cached_attr {
            Some((ep, hits)) if ep == self.state.epoch => hits,
            _ => {
                let hits = receiver_hits_attr_container(
                    self.checker,
                    recv,
                    self.state,
                    self.aliases,
                    None,
                );
                *cached_attr = Some((self.state.epoch, hits));
                hits
            }
        }
    }

    fn scan_plain_chain(&mut self, start: ChainStep<'a>) {
        let mut chain: Vec<ChainStep<'a>> = vec![start];
        let mut cursor: &'a Expr = match start {
            ChainStep::Call(_, attr) => &attr.value,
            ChainStep::DirectCall(call) => &call.func,
            ChainStep::Subscript(sub) => &sub.value,
        };
        let mut innermost_call_recv: Option<&'a Expr> = match start {
            ChainStep::Call(_, attr) => Some(&attr.value),
            ChainStep::DirectCall(_) | ChainStep::Subscript(_) => None,
        };
        let mut crossed_attr = false;
        loop {
            match cursor {
                Expr::Call(inner)
                    if self.is_plain_chain_call(inner, cursor)
                        && !matches!(
                            inner.func.as_ref(),
                            Expr::Attribute(a) if is_module_name(self.checker, &a.value)
                        ) =>
                {
                    if let Expr::Attribute(inner_attr) = inner.func.as_ref() {
                        chain.push(ChainStep::Call(inner, inner_attr));
                        cursor = &inner_attr.value;
                        if !crossed_attr {
                            innermost_call_recv = Some(cursor);
                        }
                    } else {
                        chain.push(ChainStep::DirectCall(inner));
                        cursor = &inner.func;
                    }
                }
                Expr::Subscript(sub) => {
                    chain.push(ChainStep::Subscript(sub));
                    cursor = &sub.value;
                }
                Expr::Attribute(attr) => {
                    if innermost_call_recv.is_some() {
                        crossed_attr = true;
                    }
                    cursor = &attr.value;
                }
                _ => break,
            }
        }
        self.scan_expr(cursor);
        let recv_for_hits = innermost_call_recv.unwrap_or(cursor);
        let mut cached_attr_hits: Option<(u64, bool)> = None;
        let mut cached_wrapper_hits: Option<(u64, bool)> = None;
        let mut saw_row_mask = false;
        for (idx, step) in chain.into_iter().rev().enumerate() {
            match step {
                ChainStep::Subscript(sub) => {
                    if subscript_is_row_mask(self.checker, self.aliases, sub) {
                        saw_row_mask = true;
                    }
                    self.scan_subscript_indices(sub);
                }
                ChainStep::DirectCall(link) => self.finish_direct_call_step(link),
                ChainStep::Call(link, link_attr) => {
                    self.scan_call_args(&link.arguments);
                    if idx == 0
                        && let Some(container_name) =
                            fresh_container_append_name(link, &self.state.fresh_containers)
                    {
                        self.stmt_had_effect = true;
                        self.invalidate_name(container_name);
                        for arg in &link.arguments.args {
                            self.escape_containers_in(arg);
                        }
                        for kw in &link.arguments.keywords {
                            self.escape_containers_in(&kw.value);
                        }
                        continue;
                    }
                    if !is_readonly_method_shallow(
                        self.checker,
                        self.func_scope,
                        Some(&self.state.mask_indexed_frames),
                        link,
                        link_attr,
                    ) {
                        self.reset_all();
                        continue;
                    }
                    if self.state.by_root.is_empty()
                        || is_module_name(self.checker, &link_attr.value)
                        || (link_attr.attr.as_str() == "join"
                            && link_attr.value.is_string_literal_expr())
                    {
                        continue;
                    }
                    if self.cached_plain_chain_receiver_hits(
                        recv_for_hits,
                        saw_row_mask,
                        &mut cached_attr_hits,
                        &mut cached_wrapper_hits,
                    ) || call_args_take_active_root(
                        link,
                        link_attr,
                        self.state,
                        self.aliases,
                        None,
                    ) {
                        self.reset_all();
                    }
                }
            }
        }
    }

    fn scan_call_args(&mut self, arguments: &'a Arguments) {
        for arg in &arguments.args {
            if let Expr::Starred(s) = arg {
                self.scan_expr(&s.value);
                if !is_non_generator_iterable(self.checker, self.func_scope, &s.value) {
                    self.reset_all();
                }
            } else {
                self.scan_expr(arg);
            }
        }
        for kw in &arguments.keywords {
            self.scan_expr(&kw.value);
            if kw.arg.is_none()
                && !is_non_generator_iterable(self.checker, self.func_scope, &kw.value)
            {
                self.reset_all();
            }
        }
    }
}

fn push_if_repeated<'a>(mut entry: TrackedMask<'a>, findings: &mut Vec<RepeatedMaskFinding<'a>>) {
    if entry.occurrences.len() >= 2 {
        entry.occurrences.sort_by_key(Ranged::start);
        findings.push(RepeatedMaskFinding {
            first_expr: entry.first_expr,
            first_stmt: entry.first_stmt,
            occurrences: entry.occurrences,
            can_hoist: entry.can_hoist,
        });
    }
}

fn is_comparison_mask(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Compare(c)
            if c.ops.len() == 1
                && matches!(
                    c.ops[0],
                    CmpOp::Eq | CmpOp::NotEq | CmpOp::Lt | CmpOp::LtE | CmpOp::Gt | CmpOp::GtE
                )
    )
}

fn is_bitwise_mask_expr(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::BinOp(b) = expr else {
        return false;
    };
    matches!(b.op, Operator::BitAnd | Operator::BitOr | Operator::BitXor)
        && contains_mask_leaf(checker, &b.left)
        && contains_mask_leaf(checker, &b.right)
}

fn exceeds_mask_depth(expr: &Expr, max_depth: usize) -> bool {
    let mut stack = vec![(expr, 0usize)];
    while let Some((cur, depth)) = stack.pop() {
        if depth > max_depth {
            return true;
        }
        let next = depth + 1;
        match cur {
            Expr::BinOp(b) => {
                stack.push((&b.right, next));
                stack.push((&b.left, next));
            }
            Expr::UnaryOp(u) => stack.push((&u.operand, next)),
            Expr::Compare(c) => {
                for op in &c.operands {
                    stack.push((op, next));
                }
            }
            Expr::Attribute(a) => stack.push((&a.value, next)),
            Expr::Subscript(s) => {
                stack.push((&s.slice, next));
                stack.push((&s.value, next));
            }
            Expr::Call(c) => {
                stack.push((&c.func, next));
                for arg in &c.arguments.args {
                    stack.push((arg, next));
                }
                for kw in &c.arguments.keywords {
                    stack.push((&kw.value, next));
                }
            }
            Expr::Tuple(t) => {
                for elt in &t.elts {
                    stack.push((elt, next));
                }
            }
            Expr::List(l) => {
                for elt in &l.elts {
                    stack.push((elt, next));
                }
            }
            Expr::Set(s) => {
                for elt in &s.elts {
                    stack.push((elt, next));
                }
            }
            Expr::Dict(d) => {
                for item in &d.items {
                    if let Some(k) = &item.key {
                        stack.push((k, next));
                    }
                    stack.push((&item.value, next));
                }
            }
            Expr::BoolOp(b) => {
                for val in &b.values {
                    stack.push((val, next));
                }
            }
            Expr::If(t) => {
                stack.push((&t.orelse, next));
                stack.push((&t.body, next));
                stack.push((&t.test, next));
            }
            Expr::Named(n) => {
                stack.push((&n.value, next));
                stack.push((&n.target, next));
            }
            Expr::Starred(s) => stack.push((&s.value, next)),
            Expr::Slice(s) => {
                for bound in [&s.lower, &s.upper, &s.step].into_iter().flatten() {
                    stack.push((bound, next));
                }
            }
            Expr::FString(fstr) => {
                let elts = fstr
                    .value
                    .f_strings()
                    .map(|part| (&part.elements, next))
                    .collect();
                if push_interp_depth(elts, &mut stack, max_depth) {
                    return true;
                }
            }
            Expr::TString(tstr) => {
                let elts = tstr
                    .value
                    .iter()
                    .map(|part| (&part.elements, next))
                    .collect();
                if push_interp_depth(elts, &mut stack, max_depth) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn push_interp_depth<'a>(
    mut elts: Vec<(&'a ruff_python_ast::InterpolatedStringElements, usize)>,
    stack: &mut Vec<(&'a Expr, usize)>,
    max_depth: usize,
) -> bool {
    while let Some((elements, d)) = elts.pop() {
        if d > max_depth {
            return true;
        }
        for interp in elements.interpolations() {
            stack.push((&interp.expression, d));
            if let Some(spec) = &interp.format_spec {
                elts.push((&spec.elements, d + 1));
            }
        }
    }
    false
}

fn contains_mask_leaf(checker: &Checker<'_>, expr: &Expr) -> bool {
    let mut stack = vec![expr];
    while let Some(cur) = stack.pop() {
        match cur {
            Expr::Compare(_) if is_comparison_mask(cur) => return true,
            Expr::UnaryOp(u) if u.op == UnaryOp::Invert => stack.push(&u.operand),
            Expr::BinOp(b)
                if matches!(b.op, Operator::BitAnd | Operator::BitOr | Operator::BitXor) =>
            {
                stack.push(&b.right);
                stack.push(&b.left);
            }
            Expr::Call(call) if is_mask_call(checker, call) => return true,
            _ => {}
        }
    }
    false
}

fn is_boolean_mask_expr(checker: &Checker<'_>, expr: &Expr) -> bool {
    is_comparison_mask(expr)
        || is_bitwise_mask_expr(checker, expr)
        || matches!(expr, Expr::UnaryOp(u) if u.op == UnaryOp::Invert && contains_mask_leaf(checker, &u.operand))
        || matches!(expr, Expr::Call(call) if is_mask_call(checker, call))
}

fn is_isin_mask_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    matches!(call.func.as_ref(), Expr::Attribute(attr) if attr.attr.as_str() == "isin")
        && is_mask_call(checker, call)
}

fn is_mask_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    if call.arguments.args.iter().any(Expr::is_starred_expr)
        || call.arguments.keywords.iter().any(|kw| {
            kw.arg.is_none()
                || kw.arg.as_deref() == Some("out")
                || (kw.arg.as_deref() == Some("where")
                    && !matches!(kw.value, Expr::BooleanLiteral(ref b) if b.value))
                || (matches!(kw.arg.as_deref(), Some("inplace" | "overwrite_input"))
                    && !matches!(kw.value, Expr::BooleanLiteral(ref b) if !b.value))
        })
    {
        return false;
    }
    if let Expr::Name(_) = call.func.as_ref() {
        let semantic = checker.semantic();
        if (semantic.matches_qualified_name(&call.func, &["pandas", "isna"])
            || semantic.matches_qualified_name(&call.func, &["pandas", "isnull"])
            || semantic.matches_qualified_name(&call.func, &["pandas", "notna"])
            || semantic.matches_qualified_name(&call.func, &["pandas", "notnull"]))
            && checker.resolves_unambiguously_to_module(&call.func, "pandas")
        {
            return true;
        }
        if call.arguments.args.len() == 1
            && (semantic.matches_qualified_name(&call.func, &["numpy", "isnan"])
                || semantic.matches_qualified_name(&call.func, &["numpy", "isfinite"])
                || semantic.matches_qualified_name(&call.func, &["numpy", "isinf"]))
            && checker.resolves_unambiguously_to_module(&call.func, "numpy")
        {
            return true;
        }
        return false;
    }
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return false;
    };
    if is_non_pandas_numpy_module(checker, &attr.value)
        || helper_object_call_suspicious(checker, attr, &call.arguments)
    {
        return false;
    }
    match attr.attr.as_str() {
        "isin" | "between" | "duplicated" => true,
        "isna" | "isnull" | "notna" | "notnull" => {
            if is_module_name(checker, &attr.value) {
                checker.resolves_unambiguously_to_module(&call.func, "pandas")
            } else {
                true
            }
        }
        // Require `.str.<method>` so plain Python `str.startswith` / `re.Pattern.match` never fire.
        "contains" | "startswith" | "endswith" | "match" | "fullmatch" => {
            matches!(attr.value.as_ref(), Expr::Attribute(inner) if inner.attr.as_str() == "str")
        }
        // Require resolved NumPy functions with unary positional signature (no positional `out`).
        "isnan" | "isfinite" | "isinf" => {
            call.arguments.args.len() == 1
                && checker
                    .semantic()
                    .matches_qualified_name(&call.func, &["numpy", attr.attr.as_str()])
                && checker.resolves_unambiguously_to_module(&call.func, "numpy")
        }
        _ => false,
    }
}

fn is_mask_consuming_numpy_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    if call.arguments.args.iter().any(Expr::is_starred_expr)
        || call
            .arguments
            .keywords
            .iter()
            .any(|kw| kw.arg.is_none() || kw.arg.as_deref() == Some("out"))
    {
        return false;
    }
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return false;
    };
    if is_non_pandas_numpy_module(checker, &attr.value)
        || helper_object_call_suspicious(checker, attr, &call.arguments)
    {
        return false;
    }
    matches!(
        attr.attr.as_str(),
        "where" | "count_nonzero" | "nonzero" | "argwhere" | "flatnonzero"
    ) && checker
        .semantic()
        .matches_qualified_name(&call.func, &["numpy", attr.attr.as_str()])
        && checker.resolves_unambiguously_to_module(&call.func, "numpy")
}

fn is_consuming_mask_reduction(method: &str) -> bool {
    matches!(
        method,
        "sum"
            | "mean"
            | "any"
            | "all"
            | "count"
            | "min"
            | "max"
            | "argmin"
            | "argmax"
            | "idxmin"
            | "idxmax"
            | "nunique"
            | "std"
            | "var"
            | "prod"
            | "median"
            | "quantile"
            | "item"
            | "tolist"
            | "to_list"
            | "value_counts"
    )
}

fn is_fresh_container_literal(
    checker: &Checker<'_>,
    func_scope: Option<ScopeId>,
    expr: &Expr,
) -> bool {
    match expr {
        Expr::List(l) => l.elts.is_empty(),
        Expr::Dict(d) => d.items.is_empty(),
        Expr::Set(s) => s.elts.is_empty(),
        Expr::Call(call) if call.arguments.is_empty() => matches!(
            call.func.as_ref(),
            Expr::Name(n)
                if matches!(n.id.as_str(), "list" | "dict" | "set")
                    && is_unshadowed_builtin(checker, n, func_scope)
        ),
        _ => false,
    }
}

/// Returns `true` if `expr` contains an inline iterator-consuming operation (`.isin(it)`,
/// `.isin(values=it)`, `pd.Series(data=it)`, `",".join(it)`, `3 in it`, `[*it]`) where hoisting
/// would change evaluation from consuming twice to consuming once.
fn mask_may_consume_iterator<'a>(
    checker: &Checker<'a>,
    func_scope: Option<ScopeId>,
    known_frames: Option<&FxHashSet<&str>>,
    expr: &'a Expr,
) -> bool {
    struct IterCheck<'a, 'b> {
        checker: &'b Checker<'a>,
        func_scope: Option<ScopeId>,
        known_frames: Option<&'b FxHashSet<&'b str>>,
        found: bool,
    }
    impl<'a> Visitor<'a> for IterCheck<'a, '_> {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if self.found {
                return;
            }
            if let Expr::BinOp(b) = expr {
                walk_binop_leaves(b, |cur| {
                    self.visit_expr(cur);
                    !self.found
                });
                return;
            }
            if let Expr::UnaryOp(u) = expr {
                self.visit_expr(peel_unary(&u.operand));
                return;
            }
            if expr.is_starred_expr() {
                self.found = true;
                return;
            }
            if let Expr::Dict(d) = expr
                && d.items.iter().any(|item| {
                    item.key.is_none()
                        && !is_non_generator_iterable(self.checker, self.func_scope, &item.value)
                })
            {
                self.found = true;
                return;
            }
            if let Expr::Compare(cmp) = expr {
                for (op, rhs) in cmp.ops.iter().zip(cmp.operands.iter().skip(1)) {
                    if matches!(op, CmpOp::In | CmpOp::NotIn)
                        && !is_non_generator_iterable(self.checker, self.func_scope, rhs)
                    {
                        self.found = true;
                        return;
                    }
                }
            }
            if let Expr::Call(call) = expr
                && call_consumes_unproven_iterable_with_frames(
                    self.checker,
                    self.func_scope,
                    call,
                    self.known_frames,
                )
            {
                self.found = true;
                return;
            }
            visitor::walk_expr(self, expr);
        }
    }
    let mut check = IterCheck {
        checker,
        func_scope,
        known_frames,
        found: false,
    };
    check.visit_expr(expr);
    check.found
}

fn fresh_container_append_name<'a>(
    call: &'a ExprCall,
    fresh_containers: &FxHashSet<&'a str>,
) -> Option<&'a str> {
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return None;
    };
    let Expr::Name(name) = attr.value.as_ref() else {
        return None;
    };
    (fresh_containers.contains(name.id.as_str()) && matches!(attr.attr.as_str(), "append" | "add"))
        .then_some(name.id.as_str())
}

fn has_non_none_key_arg(arguments: &Arguments) -> bool {
    arguments
        .find_keyword("key")
        .is_some_and(|kw| !kw.value.is_none_literal_expr())
}

/// Shallow read-only check on a method call (does not recursively walk argument subtrees, keeping
/// mutation analysis linear on deeply nested expressions).
fn is_readonly_method_shallow<'a>(
    checker: &Checker<'a>,
    func_scope: Option<ScopeId>,
    known_frames: Option<&FxHashSet<&str>>,
    call: &'a ExprCall,
    attr: &'a ruff_python_ast::ExprAttribute,
) -> bool {
    let arguments = &call.arguments;
    if is_non_pandas_numpy_module(checker, &attr.value)
        || helper_object_call_suspicious(checker, attr, arguments)
        || call_consumes_unproven_iterable_with_frames(checker, func_scope, call, known_frames)
    {
        return false;
    }
    if arguments.args.iter().any(Expr::is_starred_expr)
        || arguments.keywords.iter().any(|kw| {
            kw.arg.is_none()
                || kw.arg.as_deref() == Some("out")
                || (kw.arg.as_deref() == Some("where")
                    && !matches!(kw.value, Expr::BooleanLiteral(ref b) if b.value))
                || (matches!(kw.arg.as_deref(), Some("inplace" | "overwrite_input"))
                    && !matches!(kw.value, Expr::BooleanLiteral(ref b) if !b.value))
        })
    {
        return false;
    }
    let method = attr.attr.as_str();
    let on_module = is_module_name(checker, &attr.value);
    let nargs = arguments.args.len();
    match method {
        // Unary NumPy ufuncs & reductions whose 2nd positional arg can be `out`.
        "abs" | "round" | "min" | "max" | "any" | "all" | "argmin" | "argmax" | "isnan"
        | "isfinite" | "isinf" | "logical_not" | "sqrt" | "log" | "exp" | "sin" | "cos" => {
            nargs <= 1
        }
        // Reductions whose positional `out` sits at index 2 on ndarray or index 2/3 on `np.*`.
        "sum" | "mean" | "std" | "var" | "prod" | "cumsum" | "cumprod" | "cummin" | "cummax"
        | "median" | "quantile" | "percentile" => {
            if on_module {
                nargs <= 2
            } else {
                nargs <= 1
            }
        }
        "logical_and" | "logical_or" => nargs <= 2,
        "clip" => {
            if on_module {
                nargs <= 3
            } else {
                nargs <= 2
            }
        }
        "sort_values" | "sort_index" => !has_non_none_key_arg(arguments),
        // `np.where(mask, x, y)` takes arrays, whereas `df.where(cond, fn)` can invoke a callback.
        "where" => on_module && checker.resolves_unambiguously_to_module(&attr.value, "numpy"),
        "query" => is_safe_query_arguments(arguments),
        // Allow only string-literal joins so `worker.join(timeout=5)` / `h.join(x)` act as barriers.
        "join" => attr.value.is_string_literal_expr(),
        // Require `.str.<method>` so arbitrary `helper.match(other)` never looks read-only.
        "contains" | "startswith" | "endswith" | "match" | "fullmatch" => {
            matches!(attr.value.as_ref(), Expr::Attribute(inner) if inner.attr.as_str() == "str")
        }
        // Require resolved NumPy / pandas modules for module-only constructors and helpers.
        "count_nonzero" | "nonzero" | "argwhere" | "flatnonzero" | "array" | "asarray" => {
            on_module && checker.resolves_unambiguously_to_module(&attr.value, "numpy")
        }
        "Series" | "DataFrame" => {
            on_module && checker.resolves_unambiguously_to_module(&attr.value, "pandas")
        }
        "count" | "nunique" | "unique" | "describe" | "value_counts" | "head" | "tail" | "copy"
        | "astype" | "to_numpy" | "to_list" | "tolist" | "item" | "idxmin" | "idxmax" | "isna"
        | "isnull" | "notna" | "notnull" | "isin" | "between" | "duplicated" | "diff" | "shift"
        | "pct_change" | "fillna" | "dropna" | "reset_index" | "rolling" | "expanding" | "ewm"
        | "resample" | "select" | "drop" | "lower" | "upper" | "strip" | "slice" | "len"
        | "keys" | "items" | "values" => true,
        _ => false,
    }
}

fn is_readonly_call_shallow<'a>(
    checker: &Checker<'a>,
    func_scope: Option<ScopeId>,
    known_frames: Option<&FxHashSet<&str>>,
    call: &'a ExprCall,
) -> bool {
    match call.func.as_ref() {
        Expr::Attribute(attr) => {
            is_readonly_method_shallow(checker, func_scope, known_frames, call, attr)
        }
        Expr::Name(name) => {
            if (checker
                .semantic()
                .matches_qualified_name(&call.func, &["pandas", "Series"])
                || checker
                    .semantic()
                    .matches_qualified_name(&call.func, &["pandas", "DataFrame"]))
                && checker.resolves_unambiguously_to_module(&call.func, "pandas")
            {
                return !call.arguments.args.iter().any(Expr::is_starred_expr)
                    && !call.arguments.keywords.iter().any(|kw| kw.arg.is_none())
                    && !call_consumes_unproven_iterable_with_frames(
                        checker,
                        func_scope,
                        call,
                        known_frames,
                    );
            }
            is_mask_call(checker, call)
                || is_safe_builtin_call(checker, func_scope, name, &call.arguments)
        }
        _ => false,
    }
}

fn live_mask_idx<'a>(state: &BlockState<'a>, expr: &'a Expr) -> Option<usize> {
    if state.by_expr.is_empty() || exceeds_mask_depth(expr, 256) {
        return None;
    }
    let key = ComparableExpr::from(expr);
    state
        .by_expr
        .get(&key)
        .copied()
        .filter(|&idx| state.active[idx].is_some())
}

fn has_live_root_or_alias(
    state: &BlockState<'_>,
    aliases: &AliasGraph<'_>,
    name: &str,
    exclude: Option<usize>,
) -> bool {
    let live_other = |indices: &FxHashSet<usize>| {
        indices
            .iter()
            .any(|&idx| Some(idx) != exclude && state.active[idx].is_some())
    };
    if state.by_root.get(name).is_some_and(live_other) {
        return true;
    }
    aliases
        .component(name)
        .and_then(|comp| state.by_component.get(&comp))
        .is_some_and(live_other)
}

/// Extracts the base frame name when `expr` is rooted at a string-key subscript (e.g. `df["d"]`,
/// `df["d"].abs()`, `df["s"].str.lower()`).
fn string_subscript_frame_root(expr: &Expr) -> Option<&str> {
    let mut cursor = expr;
    let mut saw_str_subscript = false;
    loop {
        match cursor {
            Expr::Name(n) => return saw_str_subscript.then_some(n.id.as_str()),
            Expr::Subscript(s) => {
                if s.slice.is_string_literal_expr() {
                    saw_str_subscript = true;
                }
                cursor = &s.value;
            }
            Expr::Attribute(a) => cursor = &a.value,
            Expr::Call(c) => {
                let Expr::Attribute(a) = c.func.as_ref() else {
                    return None;
                };
                cursor = &a.value;
            }
            _ => return None,
        }
    }
}

fn collect_string_subscript_roots(expr: &Expr) -> Vec<&str> {
    struct SubRootFinder<'a> {
        roots: Vec<&'a str>,
    }
    impl<'a> Visitor<'a> for SubRootFinder<'a> {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if let Expr::BinOp(b) = expr {
                walk_binop_leaves(b, |cur| {
                    self.visit_expr(cur);
                    true
                });
                return;
            }
            if let Expr::UnaryOp(u) = expr {
                self.visit_expr(peel_unary(&u.operand));
                return;
            }
            if let Expr::Subscript(sub) = expr
                && sub.slice.is_string_literal_expr()
                && let Some(root) = target_root_name(&sub.value)
                && !self.roots.contains(&root)
            {
                self.roots.push(root);
            }
            visitor::walk_expr(self, expr);
        }
    }
    let mut finder = SubRootFinder { roots: Vec::new() };
    finder.visit_expr(expr);
    finder.roots
}

fn shares_live_subscript_frame(state: &BlockState<'_>, frame_root: &str, arg_name: &str) -> bool {
    if arg_name == frame_root {
        return false;
    }
    let (Some(frame_set), Some(arg_set)) =
        (state.by_root.get(frame_root), state.by_root.get(arg_name))
    else {
        return false;
    };
    let (smaller, larger) = if arg_set.len() <= frame_set.len() {
        (arg_set, frame_set)
    } else {
        (frame_set, arg_set)
    };
    smaller.iter().any(|&idx| {
        larger.contains(&idx)
            && state.active[idx].as_ref().is_some_and(|m| {
                m.subscript_roots.contains(&frame_root)
                    && !m.subscript_roots.contains(&arg_name)
                    && m.roots.contains(arg_name)
            })
    })
}

fn has_live_distinct_alias(
    state: &BlockState<'_>,
    aliases: &AliasGraph<'_>,
    comp: usize,
    recv_name: &str,
    exclude: Option<usize>,
) -> bool {
    // O(1) check: trigger when a wrapper receiver (`unknown_call_names` and not itself a
    // mask-indexed frame) shares a component with a multi-root live mask (e.g. `x > box.limit`),
    // OR when any live mask in `comp` (other than `exclude`) does not contain `recv_name` at all.
    if aliases.unknown_call_names.contains(recv_name)
        && !state.mask_indexed_frames.contains(recv_name)
        && let Some(multi) = state.by_multi_comp.get(&comp)
    {
        let excluded = exclude.is_some_and(|i| multi.contains(&i));
        if multi.len() > usize::from(excluded) {
            return true;
        }
    }
    let Some(in_comp) = state.by_component.get(&comp) else {
        return false;
    };
    let own = state.by_root.get(recv_name);
    let excluded =
        exclude.is_some_and(|i| in_comp.contains(&i) && !own.is_some_and(|s| s.contains(&i)));
    in_comp.len() > own.map_or(0, FxHashSet::len) + usize::from(excluded)
}

fn peel_method_chain_base<'a>(checker: &Checker<'a>, expr: &'a Expr) -> &'a Expr {
    let mut cursor = expr;
    loop {
        match cursor {
            Expr::Call(call)
                if matches!(
                    call.func.as_ref(),
                    Expr::Attribute(attr) if !is_module_name(checker, &attr.value)
                ) =>
            {
                if let Expr::Attribute(attr) = call.func.as_ref() {
                    cursor = &attr.value;
                }
            }
            Expr::Subscript(sub) => cursor = &sub.value,
            _ => return cursor,
        }
    }
}

fn is_shallow_attr_expr(expr: &Expr) -> bool {
    let mut depth = 0u8;
    let mut cursor = expr;
    loop {
        match cursor {
            Expr::Name(_) => return true,
            Expr::Attribute(a) if depth < 4 => {
                depth += 1;
                cursor = &a.value;
            }
            _ => return false,
        }
    }
}

fn expr_references_name(expr: &Expr, target: &str) -> bool {
    struct NameRefFinder<'a> {
        target: &'a str,
        found: bool,
    }
    impl<'a> Visitor<'a> for NameRefFinder<'_> {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if self.found {
                return;
            }
            if let Expr::BinOp(b) = expr {
                walk_binop_leaves(b, |cur| {
                    self.visit_expr(cur);
                    !self.found
                });
                return;
            }
            if let Expr::UnaryOp(u) = expr {
                self.visit_expr(peel_unary(&u.operand));
                return;
            }
            if let Expr::Name(n) = expr
                && n.id.as_str() == self.target
            {
                self.found = true;
                return;
            }
            visitor::walk_expr(self, expr);
        }
    }
    let mut finder = NameRefFinder {
        target,
        found: false,
    };
    finder.visit_expr(expr);
    finder.found
}

fn subscript_is_row_mask<'a>(
    checker: &Checker<'a>,
    aliases: &AliasGraph<'a>,
    sub: &'a ExprSubscript,
) -> bool {
    if aliases.is_literal_table(checker, &sub.value) {
        return false;
    }
    if aliases.containers.contains(&sub.value)
        && !target_root_name(&sub.value).is_some_and(|root| expr_references_name(&sub.slice, root))
    {
        return false;
    }
    if is_boolean_mask_expr(checker, &sub.slice) {
        return true;
    }
    matches!(
        sub.value.as_ref(),
        Expr::Attribute(attr) if attr.attr.as_str() == "loc"
    ) && matches!(
        sub.slice.as_ref(),
        Expr::Tuple(t) if t.elts.first().is_some_and(|e| is_boolean_mask_expr(checker, e))
    )
}

fn has_live_distinct_attr_container(
    state: &BlockState<'_>,
    aliases: &AliasGraph<'_>,
    root: &str,
    exclude: Option<usize>,
) -> bool {
    let Some(comp) = aliases.component(root) else {
        return false;
    };
    if let Some(multi) = state.by_attr_multi_comp.get(&comp) {
        let excluded = exclude.is_some_and(|i| multi.contains(&i));
        if multi.len() > usize::from(excluded) {
            return true;
        }
    }
    let Some(in_comp) = state.by_attr_container_comp.get(&comp) else {
        return false;
    };
    let own = state.by_attr_container_root.get(root);
    let excluded =
        exclude.is_some_and(|i| in_comp.contains(&i) && !own.is_some_and(|s| s.contains(&i)));
    in_comp.len() > own.map_or(0, FxHashSet::len) + usize::from(excluded)
}

fn peel_method_chain_base_with_mask_flag<'a>(
    checker: &Checker<'a>,
    aliases: &AliasGraph<'a>,
    expr: &'a Expr,
) -> (&'a Expr, bool) {
    let mut cursor = expr;
    let mut has_row_mask = false;
    loop {
        match cursor {
            Expr::Call(call)
                if matches!(
                    call.func.as_ref(),
                    Expr::Attribute(attr) if !is_module_name(checker, &attr.value)
                ) =>
            {
                if let Expr::Attribute(attr) = call.func.as_ref() {
                    cursor = &attr.value;
                }
            }
            Expr::Subscript(sub) => {
                if subscript_is_row_mask(checker, aliases, sub) {
                    has_row_mask = true;
                }
                cursor = match sub.value.as_ref() {
                    Expr::Attribute(attr) if attr.attr.as_str() == "loc" => &attr.value,
                    other => other,
                };
            }
            _ => return (cursor, has_row_mask),
        }
    }
}

fn scan_attr_container_base<'a>(
    checker: &Checker<'a>,
    base: &'a Expr,
    state: &BlockState<'a>,
    aliases: &AliasGraph<'a>,
    exclude: Option<usize>,
) -> bool {
    const MAX_BASE_SCAN_STEPS: usize = 64;
    struct ContainerBaseScan<'a, 'b> {
        checker: &'b Checker<'a>,
        state: &'b BlockState<'a>,
        aliases: &'b AliasGraph<'a>,
        exclude: Option<usize>,
        steps: usize,
        capped: bool,
        found: bool,
    }
    impl<'a> Visitor<'a> for ContainerBaseScan<'a, '_> {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if self.found || self.capped || matches!(expr, Expr::Lambda(_)) {
                return;
            }
            if self.steps >= MAX_BASE_SCAN_STEPS {
                self.capped = true;
                return;
            }
            self.steps += 1;
            if !self.state.is_exempt_frame_receiver(self.checker, expr) {
                let has_other = |set: &FxHashSet<usize>| {
                    set.len() > usize::from(self.exclude.is_some_and(|i| set.contains(&i)))
                };
                if is_shallow_attr_expr(expr)
                    && let Some(masks) = self
                        .state
                        .by_attr_container
                        .get(&ComparableExpr::from(expr))
                    && has_other(masks)
                {
                    self.found = true;
                    return;
                }
                if let Expr::Name(n) = expr
                    && (self
                        .state
                        .by_non_shallow_attr_root
                        .get(n.id.as_str())
                        .is_some_and(has_other)
                        || self
                            .aliases
                            .component(n.id.as_str())
                            .and_then(|comp| self.state.by_attr_container_comp.get(&comp))
                            .is_some_and(has_other))
                {
                    self.found = true;
                    return;
                }
            }
            visitor::walk_expr(self, expr);
        }
    }
    let mut scan = ContainerBaseScan {
        checker,
        state,
        aliases,
        exclude,
        steps: 0,
        capped: false,
        found: false,
    };
    scan.visit_expr(base);
    scan.found || (scan.capped && expr_has_live_root_or_alias(base, state, aliases, exclude))
}

fn rooted_receiver_hits_attr_container<'a>(
    checker: &Checker<'a>,
    recv: &'a Expr,
    root: &str,
    state: &BlockState<'a>,
    aliases: &AliasGraph<'a>,
    exclude: Option<usize>,
) -> bool {
    let has_other =
        |set: &FxHashSet<usize>| set.len() > usize::from(exclude.is_some_and(|i| set.contains(&i)));
    let root_hits_non_shallow_or_comp = || {
        state
            .by_non_shallow_attr_root
            .get(root)
            .is_some_and(has_other)
            || aliases.component(root).is_some_and(|comp| {
                state
                    .by_attr_container_comp
                    .get(&comp)
                    .is_some_and(has_other)
            })
    };
    match recv {
        Expr::Name(_) => root_hits_non_shallow_or_comp(),
        Expr::Subscript(sub) => {
            if sub.value.is_name_expr()
                && let Expr::StringLiteral(key) = sub.slice.as_ref()
            {
                if state.is_exempt_frame_receiver(checker, &sub.value) {
                    return false;
                }
                return state
                    .by_non_shallow_attr_root
                    .get(root)
                    .is_some_and(has_other)
                    || has_live_distinct_attr_container(state, aliases, root, exclude)
                    || ((aliases.same_root_attr_aliases.contains(root)
                        || aliases.has_same_root_str_key(root, key.value.to_str()))
                        && state
                            .by_attr_container_root
                            .get(root)
                            .is_some_and(has_other));
            }
            let (base, has_row_mask) =
                peel_method_chain_base_with_mask_flag(checker, aliases, recv);
            if has_row_mask
                || (sub.slice.is_string_literal_expr()
                    && state.is_exempt_frame_receiver(checker, base))
            {
                return false;
            }
            let mut inner_sub = sub;
            while let Expr::Subscript(next) = inner_sub.value.as_ref() {
                inner_sub = next;
            }
            let hits_inner_str_key = inner_sub.value.is_name_expr()
                && matches!(
                    inner_sub.slice.as_ref(),
                    Expr::StringLiteral(key)
                        if aliases.has_same_root_str_key(root, key.value.to_str())
                );
            state
                .by_non_shallow_attr_root
                .get(root)
                .is_some_and(has_other)
                || has_live_distinct_attr_container(state, aliases, root, exclude)
                || ((aliases.same_root_attr_aliases.contains(root)
                    || hits_inner_str_key
                    || !sub.slice.is_string_literal_expr()
                    || AliasCollector::expr_passes_through_attr(recv))
                    && state
                        .by_attr_container_root
                        .get(root)
                        .is_some_and(has_other))
        }
        Expr::Attribute(_) => {
            if state
                .by_non_shallow_attr_root
                .get(root)
                .is_some_and(has_other)
                || ((!is_shallow_attr_expr(recv) || aliases.same_root_attr_aliases.contains(root))
                    && (state
                        .by_attr_container_root
                        .get(root)
                        .is_some_and(has_other)
                        || aliases.component(root).is_some_and(|comp| {
                            state
                                .by_attr_container_comp
                                .get(&comp)
                                .is_some_and(has_other)
                        })))
            {
                true
            } else {
                has_live_distinct_attr_container(state, aliases, root, exclude)
            }
        }
        _ => false,
    }
}

fn receiver_hits_attr_container<'a>(
    checker: &Checker<'a>,
    recv: &'a Expr,
    state: &BlockState<'a>,
    aliases: &AliasGraph<'a>,
    exclude: Option<usize>,
) -> bool {
    if state.by_attr_container.is_empty()
        && state.by_attr_container_root.is_empty()
        && state.by_attr_container_comp.is_empty()
    {
        return false;
    }
    if is_boolean_mask_expr(checker, recv) || state.is_exempt_frame_receiver(checker, recv) {
        return false;
    }
    let has_other =
        |set: &FxHashSet<usize>| set.len() > usize::from(exclude.is_some_and(|i| set.contains(&i)));
    if is_shallow_attr_expr(recv)
        && let Some(masks) = state.by_attr_container.get(&ComparableExpr::from(recv))
        && has_other(masks)
    {
        return true;
    }
    if let Some(root) = target_root_name(recv) {
        return rooted_receiver_hits_attr_container(checker, recv, root, state, aliases, exclude);
    }
    let (base, has_row_mask) = peel_method_chain_base_with_mask_flag(checker, aliases, recv);
    if has_row_mask
        || is_boolean_mask_expr(checker, base)
        || state.is_exempt_frame_receiver(checker, base)
    {
        return false;
    }
    if let Some(root) = target_root_name(base) {
        return rooted_receiver_hits_attr_container(checker, base, root, state, aliases, exclude);
    }
    scan_attr_container_base(checker, base, state, aliases, exclude)
}

fn receiver_hits_wrapper<'a>(
    checker: &Checker<'a>,
    func_scope: Option<ScopeId>,
    recv: &'a Expr,
    state: &BlockState<'a>,
    aliases: &AliasGraph<'a>,
    exclude: Option<usize>,
) -> bool {
    const MAX_BASE_SCAN_STEPS: usize = 64;
    struct WrapperBaseScan<'a, 'b> {
        checker: &'b Checker<'a>,
        func_scope: Option<ScopeId>,
        state: &'b BlockState<'a>,
        aliases: &'b AliasGraph<'a>,
        exclude: Option<usize>,
        steps: usize,
        capped: bool,
        found: bool,
    }
    impl<'a> Visitor<'a> for WrapperBaseScan<'a, '_> {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if self.found || self.capped || matches!(expr, Expr::Lambda(_)) {
                return;
            }
            if self.steps >= MAX_BASE_SCAN_STEPS {
                self.capped = true;
                return;
            }
            self.steps += 1;
            if let Expr::Call(call) = expr
                && !is_readonly_call_shallow(
                    self.checker,
                    self.func_scope,
                    Some(&self.state.mask_indexed_frames),
                    call,
                )
                && !self
                    .checker
                    .resolves_unambiguously_to_module(&call.func, "numpy")
                && !self
                    .checker
                    .resolves_unambiguously_to_module(&call.func, "pandas")
                && expr_has_live_root_or_alias(expr, self.state, self.aliases, self.exclude)
            {
                self.found = true;
                return;
            }
            if let Expr::Name(n) = expr
                && self.aliases.unknown_call_names.contains(n.id.as_str())
                && self.aliases.component(n.id.as_str()).is_some_and(|comp| {
                    self.aliases.unknown_call_components.contains(&comp)
                        && has_live_distinct_alias(
                            self.state,
                            self.aliases,
                            comp,
                            n.id.as_str(),
                            self.exclude,
                        )
                })
            {
                self.found = true;
                return;
            }
            visitor::walk_expr(self, expr);
        }
    }
    let base = peel_method_chain_base(checker, recv);
    if let Some(recv_name) = target_root_name(base) {
        if aliases.unknown_call_components.is_empty() {
            return false;
        }
        return aliases.component(recv_name).is_some_and(|comp| {
            aliases.unknown_call_components.contains(&comp)
                && has_live_distinct_alias(state, aliases, comp, recv_name, exclude)
        });
    }
    let mut scan = WrapperBaseScan {
        checker,
        func_scope,
        state,
        aliases,
        exclude,
        steps: 0,
        capped: false,
        found: false,
    };
    scan.visit_expr(base);
    scan.found || (scan.capped && expr_has_live_root_or_alias(base, state, aliases, exclude))
}

fn call_receiver_takes_active_root<'a>(
    checker: &Checker<'a>,
    func_scope: Option<ScopeId>,
    call: &'a ExprCall,
    state: &BlockState<'a>,
    aliases: &AliasGraph<'a>,
    exclude: Option<usize>,
) -> bool {
    if state.by_root.is_empty() {
        return false;
    }
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return false;
    };
    if is_module_name(checker, &attr.value)
        || (attr.attr.as_str() == "join" && attr.value.is_string_literal_expr())
    {
        return false;
    }
    receiver_hits_attr_container(checker, &attr.value, state, aliases, exclude)
        || receiver_hits_wrapper(checker, func_scope, &attr.value, state, aliases, exclude)
}

fn is_exempt_mask_frame_arg(
    attr: &ruff_python_ast::ExprAttribute,
    arg: &Expr,
    state: &BlockState<'_>,
    aliases: &AliasGraph<'_>,
) -> bool {
    let is_mask_method = matches!(
        attr.attr.as_str(),
        "between" | "isin" | "contains" | "startswith" | "endswith" | "match" | "fullmatch"
    );
    let Some(frame_root) = is_mask_method
        .then(|| string_subscript_frame_root(&attr.value))
        .flatten()
    else {
        return false;
    };
    if let Expr::Name(n) = arg
        && shares_live_subscript_frame(state, frame_root, n.id.as_str())
    {
        return true;
    }
    string_subscript_frame_root(arg).is_some_and(|arg_root| {
        arg_root == frame_root
            || (state.mask_indexed_frames.contains(frame_root)
                && !aliases.unknown_call_names.contains(frame_root))
    })
}

fn call_args_take_active_root<'a>(
    call: &'a ExprCall,
    attr: &'a ruff_python_ast::ExprAttribute,
    state: &BlockState<'a>,
    aliases: &AliasGraph<'a>,
    exclude: Option<usize>,
) -> bool {
    if call.arguments.is_empty() {
        return false;
    }
    call.arguments
        .args
        .iter()
        .chain(call.arguments.keywords.iter().map(|kw| &kw.value))
        .any(|arg| {
            !is_exempt_mask_frame_arg(attr, arg, state, aliases)
                && expr_has_live_root_or_alias(arg, state, aliases, exclude)
        })
}

/// Returns `true` when a non-module method call receives any argument containing a live mask
/// operand or a local alias of one (blocking `h.between(x, 0, 1)`, `h.between(alias, 0, 1)`,
/// `h.between([x], 0, 1)`, `h["k"].quantile([x])`, and `df["h"].quantile(x)`), while still
/// permitting shared bounds and same-frame columns across mask methods on the same live
/// subscripted frame (`df["d"].between(cut, end)`, `df["d"].isin(df["lo"])`).
fn call_takes_active_root<'a>(
    checker: &Checker<'a>,
    func_scope: Option<ScopeId>,
    call: &'a ExprCall,
    state: &BlockState<'a>,
    aliases: &AliasGraph<'a>,
    exclude: Option<usize>,
) -> bool {
    if state.by_root.is_empty() {
        return false;
    }
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return false;
    };
    if is_module_name(checker, &attr.value)
        || (attr.attr.as_str() == "join" && attr.value.is_string_literal_expr())
    {
        return false;
    }
    if receiver_hits_attr_container(checker, &attr.value, state, aliases, exclude)
        || receiver_hits_wrapper(checker, func_scope, &attr.value, state, aliases, exclude)
    {
        return true;
    }
    call_args_take_active_root(call, attr, state, aliases, exclude)
}

fn expr_has_live_root_or_alias<'a>(
    expr: &'a Expr,
    state: &BlockState<'a>,
    aliases: &AliasGraph<'a>,
    exclude: Option<usize>,
) -> bool {
    struct ActiveRootScan<'a, 'b> {
        state: &'b BlockState<'a>,
        aliases: &'b AliasGraph<'a>,
        exclude: Option<usize>,
        found: bool,
    }
    impl<'a> Visitor<'a> for ActiveRootScan<'a, '_> {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if self.found {
                return;
            }
            if let Expr::BinOp(b) = expr {
                walk_binop_leaves(b, |cur| {
                    self.visit_expr(cur);
                    !self.found
                });
                return;
            }
            if let Expr::UnaryOp(u) = expr {
                self.visit_expr(peel_unary(&u.operand));
                return;
            }
            if matches!(
                expr,
                Expr::Call(_) | Expr::Subscript(_) | Expr::Attribute(_)
            ) {
                let mut pending = Vec::new();
                let base = peel_postfix_chain(expr, None, &mut pending);
                self.visit_expr(base);
                while let Some(child) = pending.pop() {
                    if self.found {
                        return;
                    }
                    self.visit_expr(child);
                }
                return;
            }
            if let Expr::Name(n) = expr
                && has_live_root_or_alias(self.state, self.aliases, n.id.as_str(), self.exclude)
            {
                self.found = true;
                return;
            }
            visitor::walk_expr(self, expr);
        }
    }
    let mut scan = ActiveRootScan {
        state,
        aliases,
        exclude,
        found: false,
    };
    scan.visit_expr(expr);
    scan.found
}

type ActiveCheckState<'a, 'b> = (&'b BlockState<'a>, &'b AliasGraph<'a>, Option<usize>);

/// Single-pass O(N) bottom-up mutation detector (computes active-root presence during the same
/// AST traversal and optionally caches per-call mutation outcomes across nested mask calls).
struct MutationCheck<'a, 'b> {
    checker: &'b Checker<'a>,
    func_scope: Option<ScopeId>,
    state: Option<ActiveCheckState<'a, 'b>>,
    cache: Option<&'b mut FxHashMap<TextRange, bool>>,
    reject_impure_constructs: bool,
    found: bool,
    has_active: bool,
}

impl<'a, 'b> MutationCheck<'a, 'b> {
    fn new(
        checker: &'b Checker<'a>,
        func_scope: Option<ScopeId>,
        state: Option<ActiveCheckState<'a, 'b>>,
        cache: Option<&'b mut FxHashMap<TextRange, bool>>,
    ) -> Self {
        Self {
            checker,
            func_scope,
            state,
            cache,
            reject_impure_constructs: false,
            found: false,
            has_active: false,
        }
    }

    fn check_root(&mut self, expr: &'a Expr) -> bool {
        self.found = false;
        self.has_active = false;
        self.visit_expr(expr);
        self.found
    }

    fn visit_call_args_checked(
        &mut self,
        call: &'a ExprCall,
        attr_to_check: Option<&'a ruff_python_ast::ExprAttribute>,
    ) {
        for arg in call
            .arguments
            .args
            .iter()
            .chain(call.arguments.keywords.iter().map(|kw| &kw.value))
        {
            let prev_active = self.has_active;
            self.has_active = false;
            self.visit_expr(arg);
            if self.found {
                if let Some(cache) = self.cache.as_deref_mut() {
                    cache.insert(call.range(), true);
                }
                return;
            }
            if self.has_active
                && let Some(attr) = attr_to_check
                && let Some((st, aliases, _)) = self.state
                && !is_exempt_mask_frame_arg(attr, arg, st, aliases)
            {
                self.found = true;
                if let Some(cache) = self.cache.as_deref_mut() {
                    cache.insert(call.range(), true);
                }
                return;
            }
            self.has_active |= prev_active;
        }
    }

    fn visit_postfix_call_step(
        &mut self,
        link: &'a ExprCall,
        link_attr: Option<&'a ruff_python_ast::ExprAttribute>,
        base_hits: bool,
    ) {
        if let Some(cache) = self.cache.as_deref()
            && cache.get(&link.range()) == Some(&true)
        {
            self.found = true;
            return;
        }
        let known_frames = self.state.map(|(st, _, _)| &st.mask_indexed_frames);
        let (mutates, check_attr) = if let Some(attr) = link_attr {
            let non_module = !(is_module_name(self.checker, &attr.value)
                || (attr.attr.as_str() == "join" && attr.value.is_string_literal_expr()));
            let m = !is_readonly_method_shallow(
                self.checker,
                self.func_scope,
                known_frames,
                link,
                attr,
            ) || (non_module && base_hits);
            (m, non_module.then_some(attr))
        } else {
            (
                !is_readonly_call_shallow(self.checker, self.func_scope, known_frames, link),
                None,
            )
        };
        if mutates {
            self.found = true;
            if let Some(cache) = self.cache.as_deref_mut() {
                cache.insert(link.range(), true);
            }
            return;
        }
        self.visit_call_args_checked(link, check_attr);
    }

    fn visit_postfix_chain(&mut self, start: ChainStep<'a>) {
        let mut chain: Vec<ChainStep<'a>> = vec![start];
        let mut base: &'a Expr = match start {
            ChainStep::Call(_, attr) => &attr.value,
            ChainStep::DirectCall(call) => &call.func,
            ChainStep::Subscript(sub) => &sub.value,
        };
        let mut recv: Option<&'a Expr> = match start {
            ChainStep::Call(_, attr) => Some(&attr.value),
            ChainStep::DirectCall(_) | ChainStep::Subscript(_) => None,
        };
        let mut crossed_attr = false;
        loop {
            match base {
                Expr::Call(inner)
                    if !matches!(
                        inner.func.as_ref(),
                        Expr::Attribute(a) if is_module_name(self.checker, &a.value)
                    ) =>
                {
                    if let Expr::Attribute(inner_attr) = inner.func.as_ref() {
                        chain.push(ChainStep::Call(inner, inner_attr));
                        base = &inner_attr.value;
                        if !crossed_attr {
                            recv = Some(base);
                        }
                    } else {
                        chain.push(ChainStep::DirectCall(inner));
                        base = &inner.func;
                    }
                }
                Expr::Subscript(sub) => {
                    chain.push(ChainStep::Subscript(sub));
                    base = &sub.value;
                }
                Expr::Attribute(attr) => {
                    if recv.is_some() {
                        crossed_attr = true;
                    }
                    base = &attr.value;
                }
                _ => break,
            }
        }
        let base_hits = recv.is_some_and(|r| {
            self.state.is_some_and(|(st, aliases, exclude)| {
                !st.by_root.is_empty()
                    && (receiver_hits_attr_container(self.checker, r, st, aliases, exclude)
                        || receiver_hits_wrapper(
                            self.checker,
                            self.func_scope,
                            r,
                            st,
                            aliases,
                            exclude,
                        ))
            })
        });
        self.visit_expr(base);
        if self.found {
            return;
        }
        for step in chain.into_iter().rev() {
            match step {
                ChainStep::Subscript(sub) => {
                    if slice_may_invoke_callable(self.checker, self.func_scope, &sub.slice) {
                        self.found = true;
                        return;
                    }
                    self.visit_expr(&sub.slice);
                }
                ChainStep::DirectCall(link) => self.visit_postfix_call_step(link, None, false),
                ChainStep::Call(link, attr) => {
                    self.visit_postfix_call_step(link, Some(attr), base_hits);
                }
            }
            if self.found {
                return;
            }
        }
    }

    fn visit_call(&mut self, call: &'a ExprCall) {
        if let Some(cache) = self.cache.as_deref()
            && cache.get(&call.range()) == Some(&true)
        {
            self.found = true;
            return;
        }
        if let Expr::Attribute(attr) = call.func.as_ref()
            && matches!(
                attr.value.as_ref(),
                Expr::Call(_) | Expr::Subscript(_) | Expr::Attribute(_)
            )
        {
            self.visit_postfix_chain(ChainStep::Call(call, attr));
            return;
        }
        if matches!(call.func.as_ref(), Expr::Call(_) | Expr::Subscript(_)) {
            self.visit_postfix_chain(ChainStep::DirectCall(call));
            return;
        }
        let known_frames = self.state.map(|(st, _, _)| &st.mask_indexed_frames);
        if !is_readonly_call_shallow(self.checker, self.func_scope, known_frames, call)
            || self.state.is_some_and(|(st, aliases, exclude)| {
                call_receiver_takes_active_root(
                    self.checker,
                    self.func_scope,
                    call,
                    st,
                    aliases,
                    exclude,
                )
            })
        {
            self.found = true;
            if let Some(cache) = self.cache.as_deref_mut() {
                cache.insert(call.range(), true);
            }
            return;
        }
        let attr_to_check = match call.func.as_ref() {
            Expr::Attribute(attr)
                if !(is_module_name(self.checker, &attr.value)
                    || (attr.attr.as_str() == "join" && attr.value.is_string_literal_expr())) =>
            {
                Some(attr)
            }
            _ => None,
        };
        self.visit_expr(&call.func);
        if self.found {
            if let Some(cache) = self.cache.as_deref_mut() {
                cache.insert(call.range(), true);
            }
            return;
        }
        self.visit_call_args_checked(call, attr_to_check);
    }
}

impl<'a> Visitor<'a> for MutationCheck<'a, '_> {
    fn visit_expr(&mut self, expr: &'a Expr) {
        if self.found {
            return;
        }
        match expr {
            Expr::Name(n) => {
                if !self.has_active
                    && self.state.is_some_and(|(st, aliases, exclude)| {
                        has_live_root_or_alias(st, aliases, n.id.as_str(), exclude)
                    })
                {
                    self.has_active = true;
                }
            }
            Expr::Named(_) | Expr::Await(_) | Expr::Yield(_) | Expr::YieldFrom(_) => {
                self.found = true;
            }
            Expr::Starred(s) => {
                if !is_non_generator_iterable(self.checker, self.func_scope, &s.value) {
                    self.found = true;
                    return;
                }
                visitor::walk_expr(self, expr);
            }
            Expr::Dict(d) => {
                if d.items.iter().any(|item| {
                    item.key.is_none()
                        && !is_non_generator_iterable(self.checker, self.func_scope, &item.value)
                }) {
                    self.found = true;
                    return;
                }
                visitor::walk_expr(self, expr);
            }
            Expr::Compare(cmp) => {
                if cmp
                    .ops
                    .iter()
                    .zip(cmp.operands.iter().skip(1))
                    .any(|(op, rhs)| {
                        matches!(op, CmpOp::In | CmpOp::NotIn)
                            && !is_non_generator_iterable(self.checker, self.func_scope, rhs)
                    })
                {
                    self.found = true;
                    return;
                }
                visitor::walk_expr(self, expr);
            }
            Expr::ListComp(c) => {
                if self.reject_impure_constructs
                    || comprehension_iter_may_mutate(self.checker, self.func_scope, &c.generators)
                {
                    self.found = true;
                    return;
                }
                visitor::walk_expr(self, expr);
            }
            Expr::SetComp(c) => {
                if self.reject_impure_constructs
                    || comprehension_iter_may_mutate(self.checker, self.func_scope, &c.generators)
                {
                    self.found = true;
                    return;
                }
                visitor::walk_expr(self, expr);
            }
            Expr::DictComp(c) => {
                if self.reject_impure_constructs
                    || comprehension_iter_may_mutate(self.checker, self.func_scope, &c.generators)
                {
                    self.found = true;
                    return;
                }
                visitor::walk_expr(self, expr);
            }
            Expr::Generator(c) => {
                if self.reject_impure_constructs
                    || comprehension_iter_may_mutate(self.checker, self.func_scope, &c.generators)
                {
                    self.found = true;
                    return;
                }
                visitor::walk_expr(self, expr);
            }
            Expr::Lambda(lambda) => {
                if self.reject_impure_constructs {
                    self.found = true;
                    return;
                }
                if let Some(params) = &lambda.parameters {
                    for param in params.iter_non_variadic_params() {
                        if let Some(default) = param.default() {
                            self.visit_expr(default);
                        }
                    }
                }
            }
            Expr::BinOp(b) => walk_binop_leaves(b, |cur| {
                self.visit_expr(cur);
                !self.found
            }),
            Expr::UnaryOp(u) => self.visit_expr(peel_unary(&u.operand)),
            Expr::Subscript(sub) => self.visit_postfix_chain(ChainStep::Subscript(sub)),
            Expr::Attribute(attr) => {
                let mut cur: &'a Expr = &attr.value;
                while let Expr::Attribute(inner) = cur {
                    cur = &inner.value;
                }
                self.visit_expr(cur);
            }
            Expr::Call(call) => self.visit_call(call),
            _ => visitor::walk_expr(self, expr),
        }
    }
}

fn expr_may_mutate_with_state<'a>(
    checker: &Checker<'a>,
    func_scope: Option<ScopeId>,
    state: Option<ActiveCheckState<'a, '_>>,
    expr: &'a Expr,
) -> bool {
    let mut check = MutationCheck::new(checker, func_scope, state, None);
    check.check_root(expr)
}

fn expr_mutates_mask_inner<'a>(
    checker: &Checker<'a>,
    func_scope: Option<ScopeId>,
    state: Option<ActiveCheckState<'a, '_>>,
    expr: &'a Expr,
) -> bool {
    let mut stack = vec![expr];
    while let Some(cur) = stack.pop() {
        match cur {
            Expr::BinOp(b)
                if matches!(b.op, Operator::BitAnd | Operator::BitOr | Operator::BitXor) =>
            {
                stack.push(&b.right);
                stack.push(&b.left);
            }
            Expr::UnaryOp(u) if u.op == UnaryOp::Invert => stack.push(&u.operand),
            Expr::Call(call) if is_isin_mask_call(checker, call) => {
                if state.is_some_and(|(st, aliases, exclude)| {
                    call_takes_active_root(checker, func_scope, call, st, aliases, exclude)
                }) {
                    return true;
                }
                let Expr::Attribute(attr) = call.func.as_ref() else {
                    return true;
                };
                if expr_may_mutate_with_state(checker, func_scope, state, &attr.value)
                    || call
                        .arguments
                        .args
                        .iter()
                        .chain(call.arguments.keywords.iter().map(|kw| &kw.value))
                        .any(|a| expr_may_mutate_with_state(checker, func_scope, state, a))
                {
                    return true;
                }
            }
            _ => {
                if expr_may_mutate_with_state(checker, func_scope, state, cur) {
                    return true;
                }
            }
        }
    }
    false
}

fn is_pure_repeatable_mask<'a>(
    checker: &Checker<'a>,
    func_scope: Option<ScopeId>,
    expr: &'a Expr,
) -> bool {
    let mut stack = vec![expr];
    while let Some(cur) = stack.pop() {
        match cur {
            Expr::BinOp(b)
                if matches!(b.op, Operator::BitAnd | Operator::BitOr | Operator::BitXor) =>
            {
                stack.push(&b.right);
                stack.push(&b.left);
            }
            Expr::UnaryOp(u) if u.op == UnaryOp::Invert => stack.push(&u.operand),
            Expr::Call(call) if is_isin_mask_call(checker, call) => {
                let Expr::Attribute(attr) = call.func.as_ref() else {
                    return false;
                };
                stack.push(&attr.value);
                for arg in &call.arguments.args {
                    stack.push(arg);
                }
                for kw in &call.arguments.keywords {
                    stack.push(&kw.value);
                }
            }
            _ => {
                let mut check = MutationCheck::new(checker, func_scope, None, None);
                check.reject_impure_constructs = true;
                if check.check_root(cur) {
                    return false;
                }
            }
        }
    }
    true
}

fn is_scalar_primitive_name(checker: &Checker<'_>, name: &ExprName) -> bool {
    let semantic = checker.semantic();
    let Some(id) = semantic.resolve_name(name) else {
        return false;
    };
    let binding = semantic.binding(id);
    if !is_sole_scope_binding(semantic, id, name.id.as_str())
        || checker.externally_rebound(binding.scope, name.id.as_str())
        || semantic.rebinding_scopes(id).is_some()
    {
        return false;
    }
    let ann = match (&binding.kind, binding.statement(semantic)) {
        (BindingKind::Argument, Some(Stmt::FunctionDef(function))) => function
            .parameters
            .iter_non_variadic_params()
            .find(|param| param.identifier() == binding.range)
            .and_then(|param| param.annotation()),
        (BindingKind::Assignment | BindingKind::Annotation, Some(Stmt::AnnAssign(ann))) => {
            Some(ann.annotation.as_ref())
        }
        _ => None,
    };
    ann.and_then(|a| semantic.resolve_qualified_name(a))
        .is_some_and(|qn| {
            matches!(
                qn.segments(),
                ["", "int" | "float" | "bool" | "str" | "bytes" | "complex"]
            )
        })
}

fn is_provably_scalar_mask(checker: &Checker<'_>, expr: &Expr) -> bool {
    let mut stack = vec![expr];
    let mut saw_name = false;
    while let Some(cur) = stack.pop() {
        match cur {
            Expr::BinOp(b) => {
                stack.push(&b.right);
                stack.push(&b.left);
            }
            Expr::UnaryOp(u) => stack.push(&u.operand),
            Expr::Compare(c) => {
                for operand in &c.operands {
                    stack.push(operand);
                }
            }
            Expr::NumberLiteral(_)
            | Expr::BooleanLiteral(_)
            | Expr::StringLiteral(_)
            | Expr::BytesLiteral(_)
            | Expr::NoneLiteral(_) => {}
            Expr::Name(n) => {
                if !is_scalar_primitive_name(checker, n) {
                    return false;
                }
                saw_name = true;
            }
            _ => return false,
        }
    }
    saw_name
}

fn is_scalar_index_table_param(checker: &Checker<'_>, name: &ExprName) -> bool {
    let semantic = checker.semantic();
    let Some(id) = semantic.resolve_name(name) else {
        return false;
    };
    let binding = semantic.binding(id);
    if !is_sole_scope_binding(semantic, id, name.id.as_str())
        || checker.externally_rebound(binding.scope, name.id.as_str())
        || semantic.rebinding_scopes(id).is_some()
    {
        return false;
    }
    let (BindingKind::Argument, Some(Stmt::FunctionDef(function))) =
        (&binding.kind, binding.statement(semantic))
    else {
        return false;
    };
    function
        .parameters
        .iter_non_variadic_params()
        .find(|param| param.identifier() == binding.range)
        .and_then(|param| param.annotation())
        .is_some_and(|ann| {
            semantic
                .resolve_qualified_name(map_subscript(ann))
                .is_some_and(|qn| {
                    matches!(
                        qn.segments(),
                        ["", "str" | "bytes" | "tuple" | "list" | "dict"]
                            | [
                                "typing" | "collections",
                                "Tuple" | "List" | "Dict" | "Sequence" | "Mapping"
                            ]
                            | ["collections", "abc", "Sequence" | "Mapping"]
                    )
                })
        })
}

fn is_direct_literal_table(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Tuple(_)
            | Expr::List(_)
            | Expr::Dict(_)
            | Expr::StringLiteral(_)
            | Expr::BytesLiteral(_)
    )
}

fn is_literal_table_cached<'a>(
    checker: &Checker<'a>,
    expr: &'a Expr,
    cache: &mut FxHashMap<&'a str, bool>,
) -> bool {
    if is_direct_literal_table(expr) {
        return true;
    }
    let Expr::Name(n) = expr else {
        return false;
    };
    if let Some(&cached) = cache.get(n.id.as_str()) {
        return cached;
    }
    let result = is_scalar_index_table_param(checker, n)
        || (!is_ambiguous_global_star_binding(checker, expr)
            && checker.all_assignments_match(expr, is_direct_literal_table));
    cache.insert(n.id.as_str(), result);
    result
}

fn is_scalar_only_reduction(method: &str) -> bool {
    matches!(
        method,
        "any"
            | "all"
            | "mean"
            | "std"
            | "var"
            | "median"
            | "count"
            | "nunique"
            | "quantile"
            | "idxmin"
            | "idxmax"
    )
}

struct AliasSourceCollector<'a, 'b> {
    checker: &'b Checker<'a>,
    func_scope: Option<ScopeId>,
    literal_tables: &'b mut FxHashMap<&'a str, bool>,
    containers: &'b ScalarContainers<'a>,
    local_closures: &'b FxHashSet<&'a str>,
    visited_closures: &'b FxHashSet<&'a str>,
    closure_effects: &'b FxHashMap<&'a str, ClosureEffects<'a>>,
    out: &'b mut Vec<&'a str>,
}

impl<'a> AliasSourceCollector<'a, '_> {
    fn collect_comp(&mut self, elt: &'a Expr, generators: &'a [ruff_python_ast::Comprehension]) {
        self.collect(elt);
        for comp in generators {
            self.collect(&comp.iter);
        }
    }

    fn collect_lambda_body(&mut self, lambda: &'a ruff_python_ast::ExprLambda) {
        if let Some(params) = &lambda.parameters {
            for param in params.iter_non_variadic_params() {
                if let Some(default) = param.default() {
                    self.collect(default);
                }
            }
        }
        let start = self.out.len();
        self.collect(&lambda.body);
        if let Some(params) = &lambda.parameters {
            let param_names: FxHashSet<&'a str> =
                params.iter().map(|p| p.name().as_str()).collect();
            if !param_names.is_empty() {
                let mut write = start;
                for read in start..self.out.len() {
                    let name = self.out[read];
                    if !param_names.contains(name) {
                        self.out[write] = name;
                        write += 1;
                    }
                }
                self.out.truncate(write);
            }
        }
    }

    fn push_call_sources(&mut self, c: &'a ExprCall, stack: &mut Vec<&'a Expr>) {
        if is_mask_call(self.checker, c) {
            return;
        }
        match c.func.as_ref() {
            Expr::Attribute(a)
                if (is_consuming_mask_reduction(a.attr.as_str())
                    && is_boolean_mask_expr(self.checker, &a.value))
                    || (is_scalar_only_reduction(a.attr.as_str())
                        && string_subscript_frame_root(&a.value).is_some())
                    || ((is_scalar_only_reduction(a.attr.as_str())
                        || a.attr.as_str() == "size")
                        && matches!(
                            a.value.as_ref(),
                            Expr::Call(inner)
                                if matches!(inner.func.as_ref(), Expr::Attribute(gb) if gb.attr.as_str() == "groupby")
                        )) =>
            {
                return;
            }
            Expr::Name(n)
                if matches!(
                    n.id.as_str(),
                    "len"
                        | "int"
                        | "float"
                        | "bool"
                        | "str"
                        | "abs"
                        | "round"
                        | "any"
                        | "all"
                        | "hash"
                        | "id"
                        | "isinstance"
                        | "issubclass"
                        | "type"
                ) && is_unshadowed_builtin(self.checker, n, self.func_scope) =>
            {
                return;
            }
            Expr::Name(n)
                if self.local_closures.contains(n.id.as_str())
                    && (!self.visited_closures.contains(n.id.as_str())
                        || self
                            .closure_effects
                            .get(n.id.as_str())
                            .is_some_and(|e| !e.return_sources.is_empty())) =>
            {
                self.out.push(n.id.as_str());
            }
            Expr::Lambda(lambda) => self.collect_lambda_body(lambda),
            Expr::Subscript(_) | Expr::Call(_) | Expr::If(_) | Expr::Named(_) => {
                stack.push(&c.func);
            }
            Expr::Attribute(a) if !is_module_name(self.checker, &a.value) => {
                stack.push(&a.value);
            }
            _ => {}
        }
        for kw in c.arguments.keywords.iter().rev() {
            stack.push(&kw.value);
        }
        for arg in c.arguments.args.iter().rev() {
            stack.push(arg);
        }
    }

    fn collect(&mut self, root: &'a Expr) {
        let mut stack = vec![root];
        while let Some(expr) = stack.pop() {
            match expr {
                Expr::Name(n)
                    if !is_unshadowed_builtin(self.checker, n, self.func_scope)
                        && !is_module_name(self.checker, expr) =>
                {
                    self.out.push(n.id.as_str());
                }
                Expr::Attribute(a)
                    if !is_module_name(self.checker, &a.value)
                        && !matches!(a.attr.as_str(), "shape" | "size" | "ndim") =>
                {
                    stack.push(&a.value);
                }
                Expr::Subscript(s)
                    if !is_boolean_mask_expr(self.checker, &s.slice)
                        || is_literal_table_cached(self.checker, &s.value, self.literal_tables)
                        || self.containers.contains(&s.value) =>
                {
                    stack.push(&s.value);
                }
                Expr::Call(c) => self.push_call_sources(c, &mut stack),
                Expr::ListComp(c) => self.collect_comp(&c.elt, &c.generators),
                Expr::SetComp(c) => self.collect_comp(&c.elt, &c.generators),
                Expr::DictComp(c) => {
                    if let Some(key) = c.key.as_deref() {
                        stack.push(key);
                    }
                    self.collect_comp(&c.value, &c.generators);
                }
                Expr::Generator(c) => self.collect_comp(&c.elt, &c.generators),
                Expr::BinOp(b) if b.op == Operator::BitOr => {
                    if !is_bitwise_mask_expr(self.checker, expr) {
                        let mut bstack = vec![b.right.as_ref(), b.left.as_ref()];
                        while let Some(cur) = bstack.pop() {
                            if let Expr::BinOp(inner) = cur
                                && inner.op == Operator::BitOr
                            {
                                bstack.push(&inner.right);
                                bstack.push(&inner.left);
                            } else {
                                stack.push(cur);
                            }
                        }
                    }
                }
                Expr::BinOp(b) if matches!(b.op, Operator::Add | Operator::Mult) => {
                    if is_container_expr(self.checker, self.func_scope, expr, self.containers) {
                        let mut bstack = vec![b.right.as_ref(), b.left.as_ref()];
                        while let Some(cur) = bstack.pop() {
                            if let Expr::BinOp(inner) = cur
                                && matches!(inner.op, Operator::Add | Operator::Mult)
                            {
                                bstack.push(&inner.right);
                                bstack.push(&inner.left);
                            } else {
                                stack.push(cur);
                            }
                        }
                    }
                }
                Expr::List(l) => stack.extend(l.elts.iter().rev()),
                Expr::Tuple(t) => stack.extend(t.elts.iter().rev()),
                Expr::Set(s) => stack.extend(s.elts.iter().rev()),
                Expr::Dict(d) => {
                    for item in d.items.iter().rev() {
                        stack.push(&item.value);
                        if let Some(key) = item.key.as_ref() {
                            stack.push(key);
                        }
                    }
                }
                Expr::Starred(s) => stack.push(&s.value),
                Expr::If(t) => {
                    stack.push(&t.orelse);
                    stack.push(&t.body);
                }
                Expr::BoolOp(b) => stack.extend(b.values.iter().rev()),
                Expr::Named(n) => stack.push(&n.value),
                Expr::Lambda(lambda) => self.collect_lambda_body(lambda),
                _ => {}
            }
        }
    }
}

fn is_container_expr<'a>(
    checker: &Checker<'a>,
    func_scope: Option<ScopeId>,
    expr: &'a Expr,
    containers: &ScalarContainers<'a>,
) -> bool {
    let mut stack = vec![expr];
    while let Some(cur) = stack.pop() {
        if containers.contains(cur) {
            return true;
        }
        match cur {
            Expr::List(_)
            | Expr::Tuple(_)
            | Expr::Set(_)
            | Expr::Dict(_)
            | Expr::ListComp(_)
            | Expr::SetComp(_)
            | Expr::DictComp(_) => return true,
            Expr::Call(c)
                if matches!(
                    c.func.as_ref(),
                    Expr::Name(n)
                        if matches!(n.id.as_str(), "list" | "tuple" | "set" | "dict")
                            && is_unshadowed_builtin(checker, n, func_scope)
                ) =>
            {
                return true;
            }
            Expr::BinOp(b) if matches!(b.op, Operator::Add | Operator::BitOr | Operator::Mult) => {
                stack.push(&b.right);
                stack.push(&b.left);
            }
            _ => {}
        }
    }
    false
}

fn collect_mask_attr_containers(expr: &Expr) -> MaskAttrContainers<'_> {
    struct AttrContainerCollector<'a> {
        shallow: Vec<ComparableExpr<'a>>,
        roots: Vec<&'a str>,
        non_shallow_roots: Vec<&'a str>,
        seen_roots: FxHashSet<&'a str>,
        seen_non_shallow: FxHashSet<&'a str>,
    }
    impl<'a> Visitor<'a> for AttrContainerCollector<'a> {
        fn visit_expr(&mut self, expr: &'a Expr) {
            match expr {
                Expr::BinOp(b) => walk_binop_leaves(b, |cur| {
                    self.visit_expr(cur);
                    true
                }),
                Expr::UnaryOp(u) => self.visit_expr(peel_unary(&u.operand)),
                Expr::Call(call) => {
                    if let Expr::Attribute(attr) = call.func.as_ref() {
                        self.visit_expr(&attr.value);
                    } else {
                        self.visit_expr(&call.func);
                    }
                    for arg in &call.arguments.args {
                        self.visit_expr(arg);
                    }
                    for kw in &call.arguments.keywords {
                        self.visit_expr(&kw.value);
                    }
                }
                Expr::Attribute(attr) => {
                    let mut chain = vec![attr];
                    let mut base: &'a Expr = &attr.value;
                    while let Expr::Attribute(inner) = base {
                        chain.push(inner);
                        base = &inner.value;
                    }
                    self.visit_expr(base);
                    let base_root = target_root_name(base);
                    let base_is_name = base.is_name_expr();
                    for (rev_idx, link) in chain.iter().rev().enumerate() {
                        if matches!(
                            link.attr.as_str(),
                            "index"
                                | "columns"
                                | "values"
                                | "array"
                                | "loc"
                                | "iloc"
                                | "str"
                                | "dt"
                                | "cat"
                                | "T"
                                | "shape"
                                | "size"
                                | "dtype"
                                | "dtypes"
                                | "empty"
                                | "ndim"
                        ) {
                            continue;
                        }
                        if base_is_name && rev_idx <= 4 {
                            self.shallow.push(ComparableExpr::from(link.value.as_ref()));
                        } else if let Some(root) = base_root
                            && self.seen_non_shallow.insert(root)
                        {
                            self.non_shallow_roots.push(root);
                        }
                        if let Some(root) = base_root
                            && self.seen_roots.insert(root)
                        {
                            self.roots.push(root);
                        }
                    }
                }
                _ => visitor::walk_expr(self, expr),
            }
        }
    }
    let mut collector = AttrContainerCollector {
        shallow: Vec::new(),
        roots: Vec::new(),
        non_shallow_roots: Vec::new(),
        seen_roots: FxHashSet::default(),
        seen_non_shallow: FxHashSet::default(),
    };
    collector.visit_expr(expr);
    MaskAttrContainers {
        shallow: collector.shallow,
        roots: collector.roots,
        non_shallow_roots: collector.non_shallow_roots,
    }
}

fn collect_expr_names(expr: &Expr) -> FxHashSet<&str> {
    struct NameCollector<'a> {
        names: FxHashSet<&'a str>,
    }
    impl<'a> Visitor<'a> for NameCollector<'a> {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if let Expr::BinOp(b) = expr {
                walk_binop_leaves(b, |cur| {
                    self.visit_expr(cur);
                    true
                });
                return;
            }
            if let Expr::UnaryOp(u) = expr {
                self.visit_expr(peel_unary(&u.operand));
                return;
            }
            if matches!(
                expr,
                Expr::Call(_) | Expr::Subscript(_) | Expr::Attribute(_)
            ) {
                let mut pending = Vec::new();
                let base = peel_postfix_chain(expr, None, &mut pending);
                self.visit_expr(base);
                while let Some(child) = pending.pop() {
                    self.visit_expr(child);
                }
                return;
            }
            if let Expr::Name(n) = expr {
                self.names.insert(n.id.as_str());
                return;
            }
            visitor::walk_expr(self, expr);
        }
    }
    let mut collector = NameCollector {
        names: FxHashSet::default(),
    };
    collector.visit_expr(expr);
    collector.names
}

fn collect_function_names(checker: &Checker<'_>, func: &StmtFunctionDef) -> FxHashSet<String> {
    struct BodyNameCollector {
        names: FxHashSet<String>,
    }
    impl<'a> Visitor<'a> for BodyNameCollector {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if let Expr::BinOp(binop) = expr {
                walk_binop_leaves(binop, |cur| {
                    self.visit_expr(cur);
                    true
                });
                return;
            }
            if let Expr::UnaryOp(u) = expr {
                self.visit_expr(peel_unary(&u.operand));
                return;
            }
            if matches!(
                expr,
                Expr::Call(_) | Expr::Subscript(_) | Expr::Attribute(_)
            ) {
                let mut pending = Vec::new();
                let base = peel_postfix_chain(expr, None, &mut pending);
                self.visit_expr(base);
                while let Some(child) = pending.pop() {
                    self.visit_expr(child);
                }
                return;
            }
            if let Expr::Name(n) = expr {
                self.names.insert(n.id.to_string());
                return;
            }
            visitor::walk_expr(self, expr);
        }
    }
    let mut collector = BodyNameCollector {
        names: FxHashSet::default(),
    };
    for param in &func.parameters {
        collector.names.insert(param.name().to_string());
    }
    if let Some(scope_id) = checker.scope_id_for_range(func.range()) {
        for (bound_name, _) in checker.semantic().scopes[scope_id].bindings() {
            collector.names.insert(bound_name.to_string());
        }
    }
    collector.visit_body(&func.body);
    collector.names
}

fn allocate_mask_name(
    checker: &Checker<'_>,
    func_scope: Option<ScopeId>,
    used: &mut FxHashSet<String>,
    next_suffix: &mut usize,
) -> String {
    let semantic = checker.semantic();
    let available = |candidate: &str, used: &FxHashSet<String>| {
        !used.contains(candidate)
            && !semantic.has_builtin_binding(candidate)
            && !func_scope.is_some_and(|sid| {
                semantic
                    .scopes
                    .ancestor_ids(sid)
                    .skip(1)
                    .any(|anc| semantic.scopes[anc].get(candidate).is_some())
            })
    };
    if available("mask", used) {
        used.insert("mask".to_string());
        return "mask".to_string();
    }
    loop {
        let candidate = format!("mask_{}", *next_suffix);
        *next_suffix += 1;
        if available(&candidate, used) {
            used.insert(candidate.clone());
            return candidate;
        }
    }
}

fn build_fix<'a>(
    checker: &Checker<'a>,
    func_scope: Option<ScopeId>,
    finding: &RepeatedMaskFinding<'a>,
    used_names: &mut FxHashSet<String>,
    next_suffix: &mut usize,
) -> Option<Fix> {
    if finding
        .occurrences
        .iter()
        .any(|&range| has_comment(checker, range))
    {
        return None;
    }
    if checker
        .indexer()
        .preceded_by_continuations(finding.first_stmt.start(), checker.source())
        .is_some()
    {
        return None;
    }
    let indent = indentation(checker.source(), finding.first_stmt)?;
    let var_name = allocate_mask_name(checker, func_scope, used_names, next_suffix);
    let mask_source =
        parenthesized_if_multiline(checker, finding.first_expr, finding.first_expr.range());
    let nl = checker.stylist().line_ending().as_str();
    let binding_stmt = format!("{var_name} = {mask_source}{nl}{indent}");

    let insert = Edit::insertion(binding_stmt, finding.first_stmt.start());
    let source = checker.source();
    let replacements = finding.occurrences.iter().map(|&range| {
        Edit::range_replacement(
            pad_adjacent_identifiers(source, range, var_name.clone()),
            range,
        )
    });
    Some(Fix::unsafe_edits(insert, replacements))
}
