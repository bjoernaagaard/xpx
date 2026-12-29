//! Proves that the join keys of a pandas or Polars frame are unique.
//!
//! The proof starts at a join and works backwards. `ty` supplies the definitions that reach each
//! frame variable, [`FileFacts`] rejects frames that something may have changed since, and this
//! module knows which frame operations create, keep or end key uniqueness. Anything it does not
//! recognize ends the proof.

use std::cell::Cell;

use ruff_db::parsed::parsed_module;
use ruff_python_ast as ast;
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_text_size::{Ranged, TextRange, TextSize};
use rustc_hash::{FxHashMap, FxHashSet};
use ty_python_core::definition::{Definition, DefinitionKind};
use ty_python_core::scope::{NodeWithScopeKind, NodeWithScopeRef};
use ty_python_core::semantic_index;
use ty_python_semantic::types::ide_support::{
    ResolvedDefinition, definitions_for_callable, static_member_type_for_attribute,
};
use ty_python_semantic::types::list_members::all_members;
use ty_python_semantic::types::{Type, TypeDefinition};
use ty_python_semantic::{HasType, SemanticModel};

use crate::types::facts::{FileFacts, ObjectLibrary};
use crate::types::provenance::has_star_or_kw_spread;
use crate::types::provider::{ProbeId, TypeProvider, TypeUncertainty};

/// Upper bound on expressions visited for one join.
const MAX_PROOF_STEPS: usize = 128;
const MAX_PROOF_DEPTH: usize = 16;

/// Which rows of a join its key proof covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JoinKeyEvidence {
    /// At most one left row can match each right key in this join. For an inner merge
    /// this can hold vacuously when the right input is empty.
    pub left_unique: bool,
    /// At most one right row can match each left key, likewise allowing an empty left input.
    pub right_unique: bool,
    kind: JoinKind,
}

impl JoinKeyEvidence {
    /// Whether the join cannot repeat a row: a left join needs a unique right key, a right join
    /// needs a unique left key, and every other join needs both.
    pub fn cannot_repeat_rows(self) -> bool {
        match self.kind {
            JoinKind::Left => self.right_unique,
            JoinKind::Right => self.left_unique,
            JoinKind::Inner | JoinKind::Outer | JoinKind::Dynamic => {
                self.left_unique && self.right_unique
            }
        }
    }
}

/// Checks the keys of a `left.merge(right, ...)`, `pd.merge(left, right, ...)` or Polars
/// `left.join(right, ...)` call. Returns `None` when the call does not name its keys as string
/// literals, passes unsupported arguments such as `**kwargs`, or may run on an exception
/// path where the inferred bindings are unreliable.
///
/// The proof takes pandas uniqueness checks at their word. An `object` key column that mixes
/// `None`, `NaN` and `pd.NA` passes them although `merge` matches these values with each other.
/// Integer keys above 2**53 pass them too, and can still collide when `merge` compares them with a
/// float column. `validate=` does not detect that either.
///
/// A pandas boolean frame replaces keys with `NaN` instead of dropping rows. Only carry a key
/// proof through a column mask when the columns must be flat for rows that can match.
///
/// A column saved in a variable is not followed. `s = df["k"]; s[0] = 1` leaves `df` alone in pandas
/// 3, but `s.array[0] = 1` writes into it.
pub fn prove_join_keys<'ast>(
    facts: &FileFacts<'_, '_, 'ast>,
    call: &'ast ast::ExprCall,
    library: ObjectLibrary,
) -> Option<JoinKeyEvidence> {
    let proof = KeyProof {
        facts,
        library,
        steps_left: Cell::new(MAX_PROOF_STEPS),
    };
    let join = proof.parse_join(call)?;
    let at = call.range();
    if may_resume_after_exception(facts, call) {
        return None;
    }
    let query = |keys, other| Query {
        keys,
        place: KeyPlace::Columns,
        at,
        depth: 0,
        inner_peer: (library == ObjectLibrary::Pandas && join.kind == JoinKind::Inner)
            .then_some((other, at)),
    };
    Some(JoinKeyEvidence {
        left_unique: proof.is_unique(join.left, query(&join.left_keys, join.right)),
        right_unique: proof.is_unique(join.right, query(&join.right_keys, join.left)),
        kind: join.kind,
    })
}

/// Earliest potentially suppressed exception per function, or `None` for the
/// module. Class bodies execute in the enclosing flow, methods do not.
#[derive(Default)]
pub(super) struct JoinExits {
    first: FxHashMap<Option<TextRange>, TextSize>,
    /// A cleanup can see an earlier binding even if normal execution after it cannot.
    in_finally: FxHashSet<TextRange>,
}

impl JoinExits {
    fn record(&mut self, scope: Option<TextRange>, at: TextSize) {
        let first = self.first.entry(scope).or_insert(at);
        *first = (*first).min(at);
    }

    /// Check each context expression only once per file. `ty` can miss exceptions
    /// in expressions like dict literals, including when inferring helper results.
    fn build(facts: &FileFacts<'_, '_, '_>) -> Self {
        let mut scan = ExitScan {
            facts,
            exits: Self::default(),
            context: ExitContext::default(),
            calls: Vec::new(),
        };
        scan.visit_body(&facts.parsed().syntax().body);
        let mut pending: Vec<_> = scan.exits.first.keys().flatten().copied().collect();
        if pending.is_empty() {
            return scan.exits;
        }
        // Resolve once, then propagate back through local wrappers in any source
        // order. Removing each entry bounds the work even for recursive helpers.
        let mut callers = FxHashMap::<_, Vec<_>>::default();
        for (scope, at, invocation) in scan.calls {
            for range in invocation.local_functions(facts) {
                callers.entry(range).or_default().push((scope, at));
            }
        }
        while let Some(callee) = pending.pop() {
            if let Some(sites) = callers.remove(&callee) {
                for (scope, at) in sites {
                    scan.exits.record(scope, at);
                    pending.extend(scope);
                }
            }
        }
        scan.exits
    }
}

fn local_function<'db>(facts: &FileFacts<'_, 'db, '_>, def: Definition<'db>) -> Option<TextRange> {
    let provider = facts.provider();
    let db = provider.db();
    if def.program_file(db) == provider.program_file()
        && let DefinitionKind::Function(function) = def.kind(db)
    {
        return Some(function.node(facts.parsed()).range());
    }
    None
}

enum Invocation<'ast> {
    Call(&'ast ast::ExprCall),
    Implicit(&'ast ast::Expr),
    Property(&'ast ast::ExprAttribute),
}

impl Invocation<'_> {
    fn local_functions<'db>(&self, facts: &FileFacts<'_, 'db, '_>) -> Vec<TextRange> {
        let provider = facts.provider();
        let db = provider.db();
        let mut functions = Vec::new();
        let ty = match self {
            Self::Call(call) => {
                for def in definitions_for_callable(provider.model(), call) {
                    if let ResolvedDefinition::Definition(def) = def
                        && let Some(range) = local_function(facts, def)
                    {
                        functions.push(range);
                    }
                }
                provider.inferred_type(&call.func)
            }
            // Decorators and callbacks are invoked without an explicit call.
            Self::Implicit(expr) => provider.inferred_type(expr),
            Self::Property(attr) => static_member_type_for_attribute(provider.model(), attr),
        };
        let Some(ty) = ty else {
            return functions;
        };
        // Signature help can collapse distinct functions with identical signatures.
        // Retain every concrete function in the original union as well.
        let members = match ty {
            Type::Union(union) => union.elements(db),
            _ => std::slice::from_ref(&ty),
        };
        let env = db.program_environment();
        let mut add = |ty: Type<'db>| {
            if matches!(
                ty,
                Type::BoundMethod(_) | Type::FunctionLiteral(_) | Type::PropertyInstance(_)
            ) && let Some(TypeDefinition::Function(def)) = ty.definition(db, &env)
                && let Some(range) = local_function(facts, def)
                && !functions.contains(&range)
            {
                functions.push(range);
            }
        };
        for &member in members {
            if matches!(self, Self::Property(_)) {
                if matches!(member, Type::PropertyInstance(_)) {
                    add(member);
                }
                continue;
            }
            let methods: &[&str] = match member {
                Type::FunctionLiteral(_) | Type::BoundMethod(_) => {
                    add(member);
                    continue;
                }
                Type::ClassLiteral(_) => &["__new__", "__init__"],
                Type::NominalInstance(_) => &["__call__"],
                _ => continue,
            };
            // Only local classes can add same-file methods to this proof.
            if let Some(TypeDefinition::StaticClass(class)) = member.definition(db, &env)
                && class.program_file(db) == provider.program_file()
            {
                for method in all_members(db, &env, member) {
                    if methods.contains(&method.name.as_str()) {
                        add(method.ty);
                    }
                }
            }
        }
        functions
    }
}

#[derive(Clone, Copy, Default)]
struct ExitContext {
    scope: Option<TextRange>,
    loop_start: Option<TextSize>,
    caught_until: Option<TextSize>,
    in_finally: bool,
}

struct ExitScan<'a, 'f, 'db, 'ast> {
    facts: &'a FileFacts<'f, 'db, 'ast>,
    exits: JoinExits,
    context: ExitContext,
    calls: Vec<(Option<TextRange>, TextSize, Invocation<'ast>)>,
}

impl ExitScan<'_, '_, '_, '_> {
    fn record(&mut self, at: TextSize) {
        self.exits
            .record(self.context.scope, self.context.loop_start.unwrap_or(at));
    }
}

impl<'ast> Visitor<'ast> for ExitScan<'_, '_, '_, 'ast> {
    fn visit_stmt(&mut self, stmt: &'ast ast::Stmt) {
        let outer = self.context;
        match stmt {
            ast::Stmt::FunctionDef(function) => {
                // Only the function body runs in a new scope.
                for decorator in &function.decorator_list {
                    self.visit_decorator(decorator);
                }
                if let Some(params) = &function.type_params {
                    self.visit_type_params(params);
                }
                self.visit_parameters(&function.parameters);
                if let Some(returns) = &function.returns {
                    self.visit_annotation(returns);
                }
                self.context = ExitContext {
                    scope: Some(function.range()),
                    in_finally: outer.in_finally,
                    ..ExitContext::default()
                };
                self.visit_body(&function.body);
            }
            ast::Stmt::Try(block) => {
                // These handlers catch only exceptions from the try suite.
                if !block.handlers.is_empty() {
                    self.context.caught_until = block.body.last().map(Ranged::end);
                }
                self.visit_body(&block.body);
                self.context = outer;
                for handler in &block.handlers {
                    self.visit_except_handler(handler);
                }
                self.visit_body(&block.orelse);
                self.context.in_finally = true;
                self.visit_body(&block.finalbody);
            }
            // An exit later in the loop can matter on the next iteration.
            ast::Stmt::For(_) | ast::Stmt::While(_) => {
                self.context.loop_start.get_or_insert(stmt.start());
                walk_stmt(self, stmt);
            }
            ast::Stmt::With(block) => {
                if block.items.iter().any(|item| {
                    !propagates_exceptions(self.facts, &item.context_expr, block.is_async)
                }) {
                    self.record(stmt.end());
                }
                walk_stmt(self, stmt);
            }
            ast::Stmt::Break(_) | ast::Stmt::Continue(_) | ast::Stmt::Return(_)
                if self.context.in_finally =>
            {
                self.record(stmt.start());
                walk_stmt(self, stmt);
            }
            _ => walk_stmt(self, stmt),
        }
        self.context = outer;
    }

    fn visit_decorator(&mut self, decorator: &'ast ast::Decorator) {
        self.calls.push((
            self.context.scope,
            self.context.loop_start.unwrap_or(decorator.start()),
            Invocation::Implicit(&decorator.expression),
        ));
        self.visit_expr(&decorator.expression);
    }

    fn visit_expr(&mut self, expr: &'ast ast::Expr) {
        if let ast::Expr::Call(call) = expr {
            self.calls.push((
                self.context.scope,
                self.context.loop_start.unwrap_or(call.start()),
                Invocation::Call(call),
            ));
            if self.context.in_finally {
                self.exits.in_finally.insert(call.range());
            }
        } else if let ast::Expr::Attribute(attr) = expr
            && attr.ctx.is_load()
        {
            self.calls.push((
                self.context.scope,
                self.context.loop_start.unwrap_or(attr.start()),
                Invocation::Property(attr),
            ));
        }
        // Hashing, formatting and unpacking can raise without a checkpoint in ty.
        if let Some(end) = self.context.caught_until
            && matches!(
                expr,
                ast::Expr::Dict(_)
                    | ast::Expr::Set(_)
                    | ast::Expr::FString(_)
                    | ast::Expr::Starred(_)
            )
        {
            self.record(end);
        }
        walk_expr(self, expr);
    }
}

fn may_resume_after_exception(facts: &FileFacts<'_, '_, '_>, call: &ast::ExprCall) -> bool {
    let exits = facts.join_exits.get_or_init(|| JoinExits::build(facts));
    if exits.in_finally.contains(&call.range()) {
        return true;
    }
    if exits.first.is_empty() {
        return false;
    }
    let provider = facts.provider();
    let Some(join_scope) = provider.model().scope(call.into()) else {
        return true;
    };
    let index = semantic_index(provider.db(), provider.program_file());
    let mut deferred = false;
    for (_, scope) in index.ancestor_scopes(join_scope) {
        let key = match scope.node() {
            NodeWithScopeKind::Function(function) => Some(function.node(facts.parsed()).range()),
            NodeWithScopeKind::Module => None,
            _ => {
                deferred |= !scope.is_eager()
                    || matches!(scope.node(), NodeWithScopeKind::GeneratorExpression(_));
                continue;
            }
        };
        // A manager enclosing the join has not exited yet. A closure, however,
        // can run after the rest of its enclosing scope has executed.
        if exits
            .first
            .get(&key)
            .is_some_and(|&at| deferred || at < call.end())
        {
            return true;
        }
        deferred = true;
    }
    false
}

/// Require a concrete exit method with an explicit, unambiguously false return type.
fn propagates_exceptions(facts: &FileFacts<'_, '_, '_>, expr: &ast::Expr, is_async: bool) -> bool {
    let provider = facts.provider();
    let Some(manager @ Type::NominalInstance(_)) = provider.inferred_type(expr) else {
        return false;
    };
    let db = provider.db();
    let env = db.program_environment();
    let name = if is_async { "__aexit__" } else { "__exit__" };
    let Some(exit) = all_members(db, &env, manager)
        .into_iter()
        .find(|m| m.name == name)
    else {
        return false;
    };
    if !matches!(exit.ty, Type::BoundMethod(_)) {
        return false;
    }
    let Some(TypeDefinition::Function(def)) = exit.ty.definition(db, &env) else {
        return false;
    };
    let DefinitionKind::Function(function) = def.kind(db) else {
        return false;
    };
    let parsed = parsed_module(db, def.python_file(db)).load(db);
    let node = function.node(&parsed);
    if node.name.as_str() != name || node.is_async != is_async || !node.decorator_list.is_empty() {
        return false;
    }
    // A generator returns a truthy generator object regardless of its annotation.
    let index = semantic_index(db, def.program_file(db));
    if index
        .try_node_scope(NodeWithScopeRef::Function(node))
        .is_none_or(|scope| scope.is_generator_function(index))
    {
        return false;
    }
    let model = SemanticModel::new(db, def.program_file(db));
    node.returns
        .as_ref()
        .and_then(|ret| ret.inferred_type(&model))
        .is_some_and(|ty| {
            ty.is_none(db)
                || (matches!(ty, Type::LiteralValue(_))
                    && ty.is_assignable_to(db, &env, Type::bool_literal(false)))
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JoinKind {
    Inner,
    Left,
    Right,
    Outer,
    /// `how=` is not a literal.
    Dynamic,
}

struct Join<'ast> {
    left: &'ast ast::Expr,
    right: &'ast ast::Expr,
    left_keys: Vec<&'ast str>,
    right_keys: Vec<&'ast str>,
    kind: JoinKind,
    /// `validate="one_to_one"`, which raises unless both keys are unique.
    validated_one_to_one: bool,
    /// Both sides share the key names, so the result has one column per key.
    shares_keys: bool,
}

/// Where a frame holds the keys. `groupby(k)` without `as_index=False` moves them to the index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyPlace {
    Columns,
    Index,
    /// The index of a `DataFrame`. A list selects its columns, but on a `Series` it selects rows and
    /// can repeat them: `s[["a", "a"]]`.
    FrameIndex,
}

/// Where the evidence for at least one column comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ColumnCheck {
    Mask,
    ProjectedPeer,
    BeforeReset { named: bool },
}

/// "Are rows distinct on `keys`, held in `place`, when `at` is evaluated?"
#[derive(Clone, Copy)]
struct Query<'q, 'ast> {
    keys: &'q [&'ast str],
    place: KeyPlace,
    at: TextRange,
    depth: usize,
    /// The other input of the immediate inner merge, at the merge site.
    inner_peer: Option<(&'ast ast::Expr, TextRange)>,
}

impl Query<'_, '_> {
    fn contains(&self, key: &str) -> bool {
        self.keys.contains(&key)
    }

    /// Distinct rows on some of the keys are also distinct on all of them.
    fn covers(&self, proven: &[&str]) -> bool {
        !proven.is_empty() && proven.iter().all(|key| self.contains(key))
    }
}

/// Methods that return some rows of a frame, each at most once, or all rows in another order.
const PANDAS_ROW_METHODS: &[&str] = &[
    "copy",
    "head",
    "nlargest",
    "nsmallest",
    "sort_index",
    "sort_values",
    "tail",
];
const POLARS_ROW_METHODS: &[&str] = &[
    "clone",
    "collect",
    "drop",
    "drop_nulls",
    "gather_every",
    "head",
    "lazy",
    "limit",
    "reverse",
    "slice",
    "tail",
];

/// Aggregations that return exactly one row per group.
const PANDAS_AGGREGATIONS: &[&str] = &[
    "all", "any", "count", "first", "last", "max", "mean", "median", "min", "nunique", "prod",
    "sem", "size", "std", "sum", "var",
];
const POLARS_AGGREGATIONS: &[&str] = &[
    "agg", "all", "count", "first", "last", "len", "max", "mean", "median", "min", "n_unique",
    "sum",
];

/// Aggregations that take the function to apply as an argument.
const PANDAS_GENERIC_AGGREGATIONS: &[&str] = &["agg", "aggregate"];

/// Series methods that return a column of the same length.
const COLUMN_METHODS: &[&str] = &["abs", "astype", "clip", "fillna", "round"];

/// Expression methods that return one value per row, or one value in total.
const POLARS_ROW_EXPRESSIONS: &[&str] = &[
    "abs",
    "ceil",
    "clip",
    "contains",
    "count",
    "cum_sum",
    "date",
    "day",
    "diff",
    "ends_with",
    "fill_nan",
    "fill_null",
    "first",
    "floor",
    "is_between",
    "is_duplicated",
    "is_finite",
    "is_nan",
    "is_not_nan",
    "is_not_null",
    "is_null",
    "is_unique",
    "last",
    "len",
    "len_chars",
    "max",
    "mean",
    "median",
    "min",
    "month",
    "n_unique",
    "otherwise",
    "over",
    "rank",
    "replace",
    "replace_all",
    "round",
    "shift",
    "starts_with",
    "std",
    "strip_chars",
    "sum",
    "then",
    "to_lowercase",
    "to_uppercase",
    "var",
    "weekday",
    "when",
    "year",
];

/// Join arguments that do not affect which rows match.
const JOIN_ARGUMENTS: &[&str] = &[
    "coalesce",
    "copy",
    "how",
    "indicator",
    "left_on",
    "maintain_order",
    "on",
    "right_on",
    "sort",
    "suffix",
    "suffixes",
    "validate",
];

struct KeyProof<'f, 'a, 'db, 'ast> {
    facts: &'f FileFacts<'a, 'db, 'ast>,
    library: ObjectLibrary,
    steps_left: Cell<usize>,
}

impl<'db, 'ast> KeyProof<'_, '_, 'db, 'ast> {
    /// Uses one step of the budget. Returns `false` when none is left, which ends the proof.
    fn take_step(&self) -> bool {
        let steps_left = self.steps_left.get();
        self.steps_left.set(steps_left.saturating_sub(1));
        steps_left > 0
    }

    fn is_unique(&self, expr: &'ast ast::Expr, mut query: Query<'_, 'ast>) -> bool {
        if query.depth >= MAX_PROOF_DEPTH || !self.take_step() {
            return false;
        }
        query.depth += 1;
        if self.facts.is_foreign_frame(expr, self.library) {
            return false;
        }
        match expr {
            ast::Expr::Name(name) => self.name_is_unique(name, query),
            ast::Expr::Call(call) => {
                query.inner_peer = None;
                self.call_is_unique(call, query)
            }
            ast::Expr::Subscript(subscript) => self.subscript_is_unique(subscript, query),
            ast::Expr::If(conditional) => {
                self.is_unique(&conditional.body, query)
                    && self.is_unique(&conditional.orelse, query)
            }
            _ => false,
        }
    }

    fn name_is_unique(&self, name: &'ast ast::ExprName, query: Query<'_, 'ast>) -> bool {
        let Some(definitions) = self.facts.local_definitions(name) else {
            return false;
        };
        if query.place == KeyPlace::Columns && self.guard_proves(name, &definitions, query) {
            return true;
        }
        definitions.iter().all(|&definition| {
            let Some(value) = self.facts.definition_value(definition) else {
                return false;
            };
            let at = value.range();
            self.is_undisturbed(name, at, query.at) && self.is_unique(value, Query { at, ..query })
        })
    }

    fn is_undisturbed(&self, name: &'ast ast::ExprName, anchor: TextRange, at: TextRange) -> bool {
        self.facts
            .disturbance_between(name, self.library, anchor, at)
            .is_none()
    }

    /// Whether a check that stops on a duplicate always runs before the query point, sees the same
    /// definitions of `name`, and is followed by no write.
    fn guard_proves(
        &self,
        name: &'ast ast::ExprName,
        definitions: &[Definition<'db>],
        query: Query<'_, 'ast>,
    ) -> bool {
        self.facts.dominating_guards(query.at).any(|guard| {
            let checked = match guard {
                ast::Stmt::Assert(assert) => Some((assert.test.as_ref(), true)),
                ast::Stmt::If(if_stmt) if ends_control_flow(&if_stmt.body) => {
                    Some((if_stmt.test.as_ref(), false))
                }
                _ => None,
            };
            let frame = checked
                .and_then(|(test, holds)| self.checked_frame(test, holds, name.id.as_str(), query));
            // The anchor is the check alone, because the rest of the condition or an `else` branch
            // can still write to the frame.
            frame.is_some_and(|(frame, checked_at)| {
                self.facts
                    .local_definitions(frame)
                    .is_some_and(|seen| seen == definitions)
                    && self.is_undisturbed(name, checked_at, query.at)
                    && !self
                        .facts
                        .rebinds_between(definitions, checked_at, query.at)
                    && !definitions
                        .iter()
                        .any(|&definition| self.facts.binds_shared_object(definition))
                    && !self.facts.is_aliased_before(name, self.library, query.at)
            })
        })
    }

    /// Returns the frame that `test` proves unique on some of the query keys when it evaluates to
    /// `holds`, if that frame is the variable `name`, with the range of the check itself.
    fn checked_frame(
        &self,
        test: &'ast ast::Expr,
        holds: bool,
        name: &str,
        query: Query<'_, 'ast>,
    ) -> Option<(&'ast ast::ExprName, TextRange)> {
        match test {
            ast::Expr::UnaryOp(unary) if unary.op == ast::UnaryOp::Not => {
                self.checked_frame(&unary.operand, !holds, name, query)
            }
            // A true `and` makes every part true, and a false `or` makes every part false.
            ast::Expr::BoolOp(bool_op) if (bool_op.op == ast::BoolOp::And) == holds => bool_op
                .values
                .iter()
                .find_map(|value| self.checked_frame(value, holds, name, query)),
            _ => {
                let (frame, keys) = self.uniqueness_check(test, holds)?;
                let frame = frame.as_name_expr()?;
                (frame.id.as_str() == name && query.covers(&keys)).then_some((frame, test.range()))
            }
        }
    }

    /// Matches one comparison-free uniqueness check and returns its frame and keys. With `holds`,
    /// the check is true for unique keys. Without it, the check is true for duplicates.
    fn uniqueness_check(
        &self,
        test: &'ast ast::Expr,
        holds: bool,
    ) -> Option<(&'ast ast::Expr, Vec<&'ast str>)> {
        if holds && self.library == ObjectLibrary::Pandas {
            let attr = test.as_attribute_expr()?;
            return (attr.attr.as_str() == "is_unique")
                .then_some(())
                .and_then(|()| column_of(&attr.value));
        }
        let (reduced, reducer, arguments) = method_call(test)?;
        if !arguments.is_empty() || reducer != if holds { "all" } else { "any" } {
            return None;
        }
        let (checked, method, arguments) = method_call(reduced)?;
        match (self.library, method) {
            (ObjectLibrary::Polars, "is_unique") if holds => {
                arguments.is_empty().then(|| column_of(checked)).flatten()
            }
            (ObjectLibrary::Polars, "is_duplicated") if !holds => {
                arguments.is_empty().then(|| column_of(checked)).flatten()
            }
            (ObjectLibrary::Pandas, "duplicated") if !holds => {
                if let Some(column) = column_of(checked) {
                    return Some(column);
                }
                let keys = self.key_list(arguments.find_argument_value("subset", 0)?)?;
                Some((checked, keys))
            }
            _ => None,
        }
    }

    fn call_is_unique(&self, call: &'ast ast::ExprCall, query: Query<'_, 'ast>) -> bool {
        let Some((receiver, method, arguments)) = method_parts(call) else {
            return false;
        };
        if has_star_or_kw_spread(arguments) || arguments.find_keyword("inplace").is_some() {
            return false;
        }
        if let Some(join) = self.parse_join(call) {
            return self.join_is_unique(&join, query);
        }
        let columns = query.place == KeyPlace::Columns;
        match self.library {
            ObjectLibrary::Pandas => match method {
                "drop_duplicates" => columns && self.deduplicates(receiver, arguments, query),
                // A `Series` from another frame adds rows without a key to an empty frame.
                "assign" => {
                    writes_no_key(arguments, query)
                        && self.assign_adds_no_rows(arguments)
                        && self.is_unique(receiver, query)
                }
                "reset_index" => self.reset_index_is_unique(receiver, arguments, query),
                "drop" | "dropna" => {
                    self.drops_no_key(arguments, query) && self.is_unique(receiver, query)
                }
                _ if PANDAS_ROW_METHODS.contains(&method) => self.is_unique(receiver, query),
                _ if PANDAS_GENERIC_AGGREGATIONS.contains(&method) => {
                    self.aggregates_other_columns(arguments, query)
                        && self.pandas_group_is_unique(receiver, query)
                }
                _ => {
                    PANDAS_AGGREGATIONS.contains(&method)
                        && (method != "size" || query.place != KeyPlace::FrameIndex)
                        && self.pandas_group_is_unique(receiver, query)
                }
            },
            ObjectLibrary::Polars => match method {
                "unique" => self.deduplicates(receiver, arguments, query),
                "with_columns" => {
                    writes_no_key(arguments, query)
                        && self.all_fit_rows(arguments)
                        && self.is_unique(receiver, query)
                }
                "select" => {
                    self.positional_keys(arguments)
                        .is_some_and(|kept| query.keys.iter().all(|key| kept.contains(key)))
                        && arguments
                            .keywords
                            .iter()
                            .all(|kw| self.fits_rows(&kw.value))
                        && self.is_unique(receiver, query)
                }
                "bottom_k" | "sort" | "top_k" => {
                    self.sorts_by_rows(method, arguments) && self.is_unique(receiver, query)
                }
                "filter" => self.all_fit_rows(arguments) && self.is_unique(receiver, query),
                _ if POLARS_ROW_METHODS.contains(&method) => self.is_unique(receiver, query),
                _ => {
                    POLARS_AGGREGATIONS.contains(&method)
                        && self.polars_group_is_unique(receiver, query)
                }
            },
            ObjectLibrary::Numpy => false,
        }
    }

    /// Whether `drop` or `dropna` keeps the key columns. After a dropped key, `reset_index()` can
    /// add an index of the same name in its place.
    fn drops_no_key(&self, arguments: &'ast ast::Arguments, query: Query<'_, 'ast>) -> bool {
        arguments.find_keyword("axis").is_none()
            && arguments.find_keyword("columns").is_none_or(|columns| {
                self.key_list(&columns.value)
                    .is_some_and(|dropped| !dropped.iter().any(|key| query.contains(key)))
            })
    }

    fn deduplicates(
        &self,
        receiver: &ast::Expr,
        arguments: &'ast ast::Arguments,
        query: Query<'_, 'ast>,
    ) -> bool {
        !self.facts.is_foreign_frame(receiver, self.library)
            && arguments
                .find_argument_value("subset", 0)
                .and_then(|subset| self.key_list(subset))
                .is_some_and(|keys| query.covers(&keys))
    }

    /// `reset_index()` moves group keys from the index back to columns and keeps all columns.
    fn reset_index_is_unique(
        &self,
        receiver: &'ast ast::Expr,
        arguments: &'ast ast::Arguments,
        query: Query<'_, 'ast>,
    ) -> bool {
        let is_understood = arguments.args.is_empty()
            && arguments.keywords.iter().all(|keyword| {
                match keyword.arg.as_ref().map(ast::Identifier::as_str) {
                    Some("drop") => keyword.value.is_boolean_literal_expr(),
                    Some("name") => keyword
                        .value
                        .as_string_literal_expr()
                        .is_some_and(|name| !query.contains(name.value.to_str())),
                    _ => false,
                }
            });
        let drops_index = arguments
            .find_keyword("drop")
            .is_some_and(|keyword| is_literal_bool(&keyword.value, true));
        is_understood
            && query.place == KeyPlace::Columns
            && (self.is_unique(receiver, query)
                || (!drops_index
                    && self.is_unique(
                        receiver,
                        Query {
                            place: KeyPlace::Index,
                            ..query
                        },
                    )))
    }

    /// Whether `agg(...)` returns one row per group and names no key as an output. pandas lets an
    /// aggregate replace the key column, for example `groupby("k", as_index=False).agg(k=("v",
    /// "count"))`, and it accepts functions such as `"head"` that return several rows per group.
    fn aggregates_other_columns(&self, arguments: &ast::Arguments, query: Query<'_, '_>) -> bool {
        let named_outputs_are_understood = arguments.keywords.iter().all(|keyword| {
            let is_other_column = keyword.arg.as_ref().is_some_and(|arg| !query.contains(arg));
            let function = match &keyword.value {
                ast::Expr::Tuple(tuple) => tuple.elts.get(1),
                ast::Expr::Call(call) => call.arguments.find_argument_value("aggfunc", 1),
                _ => None,
            };
            is_other_column && function.is_some_and(|function| self.reduces_groups(function))
        });
        match &*arguments.args {
            [] => !arguments.keywords.is_empty() && named_outputs_are_understood,
            [ast::Expr::Dict(dict)] => dict.items.iter().all(|item| {
                item.key
                    .as_ref()
                    .and_then(|key| key.as_string_literal_expr())
                    .is_some_and(|key| !query.contains(key.value.to_str()))
                    && self.reduces_groups(&item.value)
            }),
            // Like `size()`, `agg("size")` returns a `Series`.
            [ast::Expr::StringLiteral(name)] if name.value.to_str() == "size" => {
                query.place != KeyPlace::FrameIndex
            }
            [function] => self.reduces_groups(function),
            _ => false,
        }
    }

    /// Whether an aggregation function returns one value per group. pandas raises when a callable
    /// does not. A variable of unknown value may hold a name such as `"head"`. A list of functions
    /// gives two column levels, and then `df["v"]` is a frame.
    fn reduces_groups(&self, expr: &ast::Expr) -> bool {
        match expr {
            ast::Expr::StringLiteral(name) => PANDAS_AGGREGATIONS.contains(&name.value.to_str()),
            ast::Expr::Lambda(_) => true,
            ast::Expr::Name(_) | ast::Expr::Attribute(_) => {
                self.facts.is_known_callable(expr) && !self.helper_can_suppress(expr)
            }
            _ => false,
        }
    }

    /// A callback passed to pandas can be invoked without a call in the source.
    fn helper_can_suppress(&self, expr: &ast::Expr) -> bool {
        let exits = self
            .facts
            .join_exits
            .get_or_init(|| JoinExits::build(self.facts));
        !exits.first.is_empty()
            && Invocation::Implicit(expr)
                .local_functions(self.facts)
                .into_iter()
                .any(|range| exits.first.contains_key(&Some(range)))
    }

    /// Matches `frame.groupby(keys, ...)`, optionally followed by a selection of other columns.
    fn pandas_group_is_unique(&self, group: &'ast ast::Expr, query: Query<'_, 'ast>) -> bool {
        // Only the groups of a `DataFrame` have columns to select with a list.
        let selects_columns = group
            .as_subscript_expr()
            .map(|subscript| subscript.slice.is_list_expr());
        let (group, selected) = match group {
            ast::Expr::Subscript(subscript) => {
                let Some(selected) = self.key_list(&subscript.slice) else {
                    return false;
                };
                (subscript.value.as_ref(), selected)
            }
            _ => (group, Vec::new()),
        };
        let Some((frame, "groupby", arguments)) = method_call(group) else {
            return false;
        };
        let is_understood = arguments.args.len() <= 1
            && arguments.keywords.iter().all(|keyword| {
                keyword.arg.as_ref().is_some_and(|arg| {
                    matches!(
                        arg.as_str(),
                        "by" | "as_index" | "sort" | "observed" | "dropna" | "group_keys"
                    )
                })
            });
        let place = match arguments.find_keyword("as_index").map(|kw| &kw.value) {
            None => Some(KeyPlace::Index),
            Some(value) if is_literal_bool(value, true) => Some(KeyPlace::Index),
            Some(value) if is_literal_bool(value, false) => Some(KeyPlace::Columns),
            Some(_) => None,
        };
        let is_expected_place = match query.place {
            KeyPlace::FrameIndex => {
                let is_frame = selects_columns.unwrap_or_else(|| {
                    let provider = self.facts.provider();
                    let evidence = provider.matches_probe(frame, ProbeId::PandasDataFrame);
                    evidence.matched
                });
                is_frame && place == Some(KeyPlace::Index)
            }
            expected => place == Some(expected),
        };
        is_understood
            && is_expected_place
            && !self.facts.is_foreign_frame(frame, self.library)
            && !has_star_or_kw_spread(arguments)
            && arguments
                .find_argument_value("by", 0)
                .and_then(|by| self.key_list(by))
                .is_some_and(|keys| {
                    query.covers(&keys) && !selected.iter().any(|column| keys.contains(column))
                })
    }

    /// Matches `frame.group_by(keys)`. Polars raises when an aggregate reuses a key name.
    fn polars_group_is_unique(&self, group: &'ast ast::Expr, query: Query<'_, 'ast>) -> bool {
        let Some((frame, "group_by", arguments)) = method_call(group) else {
            return false;
        };
        let is_understood = arguments.keywords.iter().all(|keyword| {
            keyword
                .arg
                .as_ref()
                .is_some_and(|arg| arg == "maintain_order")
        });
        is_understood
            && !self.facts.is_foreign_frame(frame, self.library)
            && self
                .positional_keys(arguments)
                .is_some_and(|keys| query.covers(&keys))
    }

    /// Whether the result of a join has distinct keys: each side then adds a key at most once.
    fn join_is_unique(&self, join: &Join<'ast>, query: Query<'_, 'ast>) -> bool {
        let keeps_keys = match (self.library, join.kind) {
            (_, JoinKind::Dynamic) => false,
            (_, JoinKind::Inner) => true,
            (ObjectLibrary::Pandas, _) => true,
            // Validation in Polars ignores null keys, and an outer join adds null keys.
            (_, JoinKind::Left) => !join.validated_one_to_one,
            _ => false,
        };
        keeps_keys
            && join.shares_keys
            && query.place == KeyPlace::Columns
            && query.covers(&join.left_keys)
            && (join.validated_one_to_one || {
                // Both sides must be unique on what the join matches, not on all queried keys.
                let matched = Query {
                    keys: &join.left_keys,
                    ..query
                };
                self.is_unique(join.left, matched) && self.is_unique(join.right, matched)
            })
    }

    fn subscript_is_unique(
        &self,
        subscript: &'ast ast::ExprSubscript,
        mut query: Query<'_, 'ast>,
    ) -> bool {
        let slice = subscript.slice.as_ref();
        let peer = query.inner_peer.take();
        if let ast::Expr::Attribute(indexer) = subscript.value.as_ref() {
            let selects_rows = match indexer.attr.as_str() {
                "loc" => slice.is_slice_expr() || self.filters_rows(slice, &indexer.value, peer),
                "iloc" => slice.is_slice_expr(),
                _ => false,
            };
            return selects_rows
                && self.library == ObjectLibrary::Pandas
                && self.is_unique(&indexer.value, query);
        }
        let keeps_keys = match slice {
            ast::Expr::Slice(_) => true,
            ast::Expr::List(_) if query.place != KeyPlace::Columns => {
                let query = Query {
                    place: KeyPlace::FrameIndex,
                    ..query
                };
                return self.key_list(slice).is_some() && self.is_unique(&subscript.value, query);
            }
            ast::Expr::List(_) => self
                .key_list(slice)
                .is_some_and(|columns| query.keys.iter().all(|key| columns.contains(key))),
            // One column of an aggregated frame keeps its group keys in the index.
            ast::Expr::StringLiteral(_) => query.place == KeyPlace::Index,
            _ => {
                self.library == ObjectLibrary::Pandas
                    && self.filters_rows(slice, &subscript.value, peer)
            }
        };
        keeps_keys && self.is_unique(&subscript.value, query)
    }

    fn assign_adds_no_rows(&self, arguments: &ast::Arguments) -> bool {
        arguments
            .keywords
            .iter()
            .all(|keyword| self.adds_no_rows(&keyword.value))
    }

    /// Whether an `assign` value is a plain Python value, or a lambda that computes one value per
    /// row from the columns of its frame.
    fn adds_no_rows(&self, value: &ast::Expr) -> bool {
        self.facts.is_scalar(value)
            || value.as_lambda_expr().is_some_and(|lambda| {
                lambda
                    .parameters
                    .iter()
                    .flat_map(|parameters| parameters.iter())
                    .next()
                    .is_some_and(|frame| self.is_row_aligned(&lambda.body, frame.name()))
            })
    }

    fn is_row_aligned(&self, expr: &ast::Expr, frame: &str) -> bool {
        match expr {
            ast::Expr::BinOp(binary) => {
                self.is_row_aligned(&binary.left, frame)
                    && self.is_row_aligned(&binary.right, frame)
            }
            ast::Expr::UnaryOp(unary) => self.is_row_aligned(&unary.operand, frame),
            ast::Expr::Compare(compare) => compare
                .operands
                .iter()
                .all(|operand| self.is_row_aligned(operand, frame)),
            _ => {
                column_frame(expr).is_some_and(|name| name.id == frame)
                    || self.facts.is_scalar(expr)
            }
        }
    }

    /// Whether the sort keys of `sort`, `top_k` or `bottom_k` have one value per row.
    fn sorts_by_rows(&self, method: &str, arguments: &ast::Arguments) -> bool {
        let fits = |by: &ast::Expr| match by {
            ast::Expr::List(list) => list.elts.iter().all(|key| self.fits_rows(key)),
            _ => self.fits_rows(by),
        };
        // The positional argument of `top_k` and `bottom_k` is the number of rows.
        (method != "sort" || arguments.args.iter().all(fits))
            && arguments
                .keywords
                .iter()
                .all(|keyword| match keyword.arg.as_deref() {
                    Some("by") => fits(&keyword.value),
                    Some(_) => true,
                    None => false,
                })
    }

    /// Whether `expr` is a Python collection, which `is_in` reads as one set of values. A Polars
    /// list column is matched row by row instead.
    fn is_collection(&self, expr: &ast::Expr) -> bool {
        let (classes, uncertainty) = self.facts.provider().nominal_fqns(expr);
        uncertainty == TypeUncertainty::None
            && !classes.is_empty()
            && classes.iter().all(|class| {
                class.module == "builtins"
                    && matches!(
                        class.name.as_str(),
                        "frozenset" | "list" | "range" | "set" | "tuple"
                    )
            })
    }

    fn all_fit_rows(&self, arguments: &ast::Arguments) -> bool {
        let keywords = arguments.keywords.iter().map(|keyword| &keyword.value);
        arguments
            .args
            .iter()
            .chain(keywords)
            .all(|value| self.fits_rows(value))
    }

    /// Whether a Polars expression has one value per row, or one value in total. Polars repeats the
    /// only row of a frame to match a longer expression such as `pl.int_range(1, 4)`.
    fn fits_rows(&self, expr: &ast::Expr) -> bool {
        let member_of = |expr| {
            let provider = self.facts.provider();
            provider.library_member(expr, self.library.root())
        };
        if !self.take_step() {
            return false;
        }
        match expr {
            ast::Expr::NoneLiteral(_) => true,
            ast::Expr::BinOp(binary) => {
                self.fits_rows(&binary.left) && self.fits_rows(&binary.right)
            }
            ast::Expr::UnaryOp(unary) => self.fits_rows(&unary.operand),
            ast::Expr::Compare(compare) => compare.operands.iter().all(|e| self.fits_rows(e)),
            // `pl.col.v`
            ast::Expr::Attribute(_) => {
                member_of(expr).is_some_and(|member| member.starts_with("col."))
            }
            ast::Expr::Call(call) => {
                let is_constructor = member_of(&call.func).is_some_and(|member| {
                    matches!(member.as_str(), "col" | "len" | "lit" | "when")
                });
                if is_constructor {
                    return self.all_fit_rows(&call.arguments);
                }
                let Some((receiver, method, arguments)) = method_parts(call) else {
                    return false;
                };
                let receiver = match receiver {
                    ast::Expr::Attribute(namespace)
                        if matches!(namespace.attr.as_str(), "dt" | "str") =>
                    {
                        &namespace.value
                    }
                    _ => receiver,
                };
                let is_row_method = match method {
                    "alias" | "cast" => true,
                    "is_in" => arguments
                        .find_argument_value("other", 0)
                        .is_some_and(|values| self.is_collection(values) || self.fits_rows(values)),
                    // `mapping_strategy="explode"` changes the number of rows.
                    "over" if arguments.find_keyword("mapping_strategy").is_some() => false,
                    _ => POLARS_ROW_EXPRESSIONS.contains(&method) && self.all_fit_rows(arguments),
                };
                is_row_method && self.fits_rows(receiver)
            }
            _ => self.facts.is_scalar(expr),
        }
    }

    fn filters_rows(
        &self,
        mask: &'ast ast::Expr,
        frame: &'ast ast::Expr,
        peer: Option<(&'ast ast::Expr, TextRange)>,
    ) -> bool {
        // pandas requires equal column depths at merge. If either input of an inner merge
        // is empty there are no matches. Do not carry this fact through intervening calls.
        frame
            .as_name_expr()
            .is_some_and(|name| self.is_row_mask(mask, name, 0))
            && (self.flat_when_nonempty(frame, mask.range(), 0, ColumnCheck::Mask)
                || peer.is_some_and(|(other, at)| {
                    // A frame with rows but no columns can join on a named index.
                    // In that case drop_duplicates skips validation of its subset.
                    other.as_subscript_expr().is_some_and(|projection| {
                        projection.slice.is_list_expr()
                            && self.key_list(&projection.slice).is_some()
                            && self.flat_when_nonempty(
                                &projection.value,
                                at,
                                0,
                                ColumnCheck::ProjectedPeer,
                            )
                    })
                }))
    }

    /// Positive evidence for a single column level. A uniqueness guard says nothing about
    /// column depth, and a write to `columns` invalidates even a known producer.
    fn flat_when_nonempty(
        &self,
        expr: &'ast ast::Expr,
        at: TextRange,
        depth: usize,
        check: ColumnCheck,
    ) -> bool {
        if depth >= MAX_PROOF_DEPTH || !self.take_step() {
            return false;
        }
        let next = |value, at| self.flat_when_nonempty(value, at, depth + 1, check);
        match expr {
            ast::Expr::Name(name) => {
                let Some(definitions) = self.facts.local_definitions(name) else {
                    return false;
                };
                definitions.into_iter().all(|definition| {
                    self.facts
                        .definition_value(definition)
                        .is_some_and(|value| {
                            self.is_undisturbed(name, value.range(), at)
                                && next(value, value.range())
                        })
                })
            }
            ast::Expr::If(branch) => next(&branch.body, at) && next(&branch.orelse, at),
            ast::Expr::Subscript(subscript) => {
                let slice = subscript.slice.as_ref();
                let frame = match subscript.value.as_ref() {
                    ast::Expr::Attribute(attr) if attr.attr.as_str() == "loc" => {
                        attr.value.as_ref()
                    }
                    ast::Expr::Attribute(attr)
                        if attr.attr.as_str() == "iloc" && slice.is_slice_expr() =>
                    {
                        attr.value.as_ref()
                    }
                    value => value,
                };
                (slice.is_slice_expr()
                    || (slice.is_list_expr() && self.key_list(slice).is_some())
                    || frame
                        .as_name_expr()
                        .is_some_and(|name| self.is_row_mask(slice, name, 0)))
                    && next(frame, at)
            }
            ast::Expr::Call(call) => {
                let Some((receiver, method, args)) = method_parts(call) else {
                    return false;
                };
                if has_star_or_kw_spread(args) || args.find_keyword("inplace").is_some() {
                    return false;
                }
                let preserves = match method {
                    // On nonempty frames pandas checks membership against complete labels.
                    // A string cannot be a tuple label, even if it names a first level.
                    "drop_duplicates" => {
                        return !matches!(check, ColumnCheck::BeforeReset { .. })
                            && !self.facts.is_foreign_frame(receiver, self.library)
                            && args
                                .find_argument_value("subset", 0)
                                .is_some_and(|subset| self.key_list(subset).is_some());
                    }
                    "agg" | "aggregate" => {
                        return matches!(method_call(receiver), Some((frame, "groupby", _))
                            if !self.facts.is_foreign_frame(frame, self.library))
                            && self.flat_aggregation(args);
                    }
                    "reset_index" => {
                        // Even a group size becomes a two-level frame with a tuple name.
                        let name = args.find_keyword("name");
                        if name.is_some_and(|kw| !kw.value.is_string_literal_expr()) {
                            return false;
                        }
                        // Restoring an index can add the very first columns to a
                        // frame on which drop_duplicates skipped subset validation.
                        if !args
                            .find_keyword("drop")
                            .is_some_and(|kw| is_literal_bool(&kw.value, true))
                        {
                            return self.flat_when_nonempty(
                                receiver,
                                at,
                                depth + 1,
                                ColumnCheck::BeforeReset {
                                    named: name.is_some(),
                                },
                            );
                        }
                        true
                    }
                    "size" => {
                        // SeriesGroupBy.size preserves a possibly tuple-valued Series name.
                        let Some((frame, "groupby", group)) = method_call(receiver) else {
                            return false;
                        };
                        return !self.facts.is_foreign_frame(frame, self.library)
                            && group
                                .find_keyword("as_index")
                                .is_none_or(|kw| is_literal_bool(&kw.value, true))
                            && (matches!(check, ColumnCheck::BeforeReset { named: true })
                                || self
                                    .facts
                                    .provider()
                                    .matches_probe(frame, ProbeId::PandasDataFrame)
                                    .matched);
                    }
                    "assign" => check == ColumnCheck::Mask && self.assign_adds_no_rows(args),
                    "drop" | "dropna" => true,
                    _ => PANDAS_ROW_METHODS.contains(&method),
                };
                preserves && next(receiver, at)
            }
            _ => false,
        }
    }

    /// Named outputs or one reduction per string label, never a list of reductions.
    fn flat_aggregation(&self, args: &ast::Arguments) -> bool {
        match &*args.args {
            [] => {
                !args.keywords.is_empty()
                    && args.find_keyword("func").is_none()
                    && args.keywords.iter().all(|kw| match &kw.value {
                        ast::Expr::Tuple(tuple) => tuple.elts.len() == 2,
                        ast::Expr::Call(call) => {
                            self.facts
                                .provider()
                                .library_member(&call.func, "pandas")
                                .as_deref()
                                == Some("NamedAgg")
                        }
                        _ => false,
                    })
            }
            [ast::Expr::Dict(dict)] => {
                !dict.items.is_empty()
                    && dict.items.iter().all(|item| {
                        item.key
                            .as_ref()
                            .is_some_and(ast::Expr::is_string_literal_expr)
                            && self.reduces_groups(&item.value)
                    })
            }
            _ => false,
        }
    }

    /// The frame read by a saved mask may have been rebound or changed before filtering.
    fn same_frame(&self, source: &'ast ast::ExprName, frame: &'ast ast::ExprName) -> bool {
        if source.id != frame.id {
            return false;
        }
        let Some(seen) = self.facts.local_definitions(source) else {
            return false;
        };
        let (start, end) = if source.start() < frame.start() {
            (source.range(), frame.range())
        } else {
            (frame.range(), source.range())
        };
        self.facts.local_definitions(frame).as_ref() == Some(&seen)
            && !self.facts.rebinds_between(&seen, start, end)
            && self.is_undisturbed(frame, start, end)
    }

    /// Whether `expr` is a boolean column computed from `frame`. A boolean frame is not a row
    /// filter: `df[df > 1]` keeps every row and replaces values, keys included, with NaN.
    fn is_row_mask(&self, expr: &'ast ast::Expr, frame: &'ast ast::ExprName, depth: usize) -> bool {
        let is_column =
            |operand| column_frame(operand).is_some_and(|source| self.same_frame(source, frame));
        if depth >= MAX_PROOF_DEPTH || !self.take_step() {
            return false;
        }
        match expr {
            ast::Expr::Compare(compare) => {
                // A comparison with a frame or a two-dimensional array is not a row filter.
                let has_one_dimension = |operand: &'ast ast::Expr| {
                    let base = match method_call(operand) {
                        Some((column, method, _))
                            if PANDAS_AGGREGATIONS.contains(&method) || method == "quantile" =>
                        {
                            column
                        }
                        _ => operand,
                    };
                    is_column(base) || self.facts.is_scalar(operand)
                };
                compare.operands.iter().any(is_column)
                    && compare.operands.iter().all(has_one_dimension)
            }
            ast::Expr::BinOp(binary)
                if matches!(
                    binary.op,
                    ast::Operator::BitAnd | ast::Operator::BitOr | ast::Operator::BitXor
                ) =>
            {
                self.is_row_mask(&binary.left, frame, depth + 1)
                    && self.is_row_mask(&binary.right, frame, depth + 1)
            }
            ast::Expr::UnaryOp(unary) if unary.op == ast::UnaryOp::Invert => {
                self.is_row_mask(&unary.operand, frame, depth + 1)
            }
            ast::Expr::Call(_) => method_call(expr).is_some_and(|(receiver, method, args)| {
                if method == "between" {
                    return is_column(receiver)
                        && !has_star_or_kw_spread(args)
                        && ["left", "right"].iter().enumerate().all(|(pos, bound)| {
                            args.find_argument_value(bound, pos).is_some_and(|value| {
                                is_column(value) || self.facts.is_scalar(value)
                            })
                        });
                }
                (method == "duplicated"
                    && receiver
                        .as_name_expr()
                        .is_some_and(|source| self.same_frame(source, frame)))
                    || (matches!(
                        method,
                        "duplicated" | "isin" | "isna" | "isnull" | "notna" | "notnull"
                    ) && is_column(receiver))
            }),
            ast::Expr::Name(name) => {
                self.facts
                    .local_definitions(name)
                    .is_some_and(|definitions| {
                        definitions.iter().all(|&definition| {
                            self.facts
                                .definition_value(definition)
                                .is_some_and(|value| {
                                    value.end() <= frame.start()
                                        && self.is_undisturbed(name, value.range(), name.range())
                                        && self.is_row_mask(value, frame, depth + 1)
                                })
                        })
                    })
            }
            _ => false,
        }
    }

    fn parse_join(&self, call: &'ast ast::ExprCall) -> Option<Join<'ast>> {
        let (receiver, method, arguments) = method_parts(call)?;
        let is_method = method
            == if self.library == ObjectLibrary::Pandas {
                "merge"
            } else {
                "join"
            };
        if !is_method || has_star_or_kw_spread(arguments) {
            return None;
        }
        let is_function = self
            .facts
            .provider()
            .library_member(&call.func, self.library.root())
            .is_some();
        // `pd.merge(left, right, how, on)` takes the left frame first.
        let offset = usize::from(is_function);
        let left = if is_function {
            arguments.find_argument_value("left", 0)?
        } else {
            receiver
        };
        let (right_name, how_position, on_position) = match self.library {
            ObjectLibrary::Pandas => ("right", 1, 2),
            ObjectLibrary::Polars => ("other", 2, 1),
            ObjectLibrary::Numpy => return None,
        };
        let is_understood = arguments.args.len() <= offset + 3
            && arguments.keywords.iter().all(|keyword| {
                keyword.arg.as_ref().is_some_and(|arg| {
                    JOIN_ARGUMENTS.contains(&arg.as_str())
                        || arg == right_name
                        || (is_function && arg == "left")
                })
            });
        if !is_understood {
            return None;
        }
        // In `mpd.merge(left, right, ...)`, where `mpd` is a module that ty cannot resolve, the
        // second frame sits in the place of `how`.
        let how_argument = arguments.args.get(offset + how_position);
        if how_argument.is_some_and(|how| !how.is_string_literal_expr()) {
            return None;
        }
        let right = arguments.find_argument_value(right_name, offset)?;
        let how = arguments.find_argument_value("how", offset + how_position);
        let kind = match how {
            None => JoinKind::Inner,
            Some(ast::Expr::StringLiteral(how)) => match how.value.to_str() {
                "inner" => JoinKind::Inner,
                "left" => JoinKind::Left,
                "right" => JoinKind::Right,
                "outer" | "full" => JoinKind::Outer,
                _ => return None,
            },
            Some(_) => JoinKind::Dynamic,
        };
        let on = arguments.find_argument_value("on", offset + on_position);
        let (left_keys, right_keys) = if let Some(on) = on {
            let keys = self.key_list(on)?;
            (keys.clone(), keys)
        } else {
            (
                self.key_list(&arguments.find_keyword("left_on")?.value)?,
                self.key_list(&arguments.find_keyword("right_on")?.value)?,
            )
        };
        let validated_one_to_one = arguments.find_keyword("validate").is_some_and(|keyword| {
            keyword
                .value
                .as_string_literal_expr()
                .is_some_and(|value| matches!(value.value.to_str(), "one_to_one" | "1:1"))
        });
        Some(Join {
            left,
            right,
            left_keys,
            right_keys,
            kind,
            validated_one_to_one,
            shares_keys: on.is_some(),
        })
    }

    /// Reads one column name, or a non-empty list or tuple of them. Polars reads `"^...$"` as a
    /// pattern that can match several columns, so such a name is not a key.
    fn key_list(&self, expr: &'ast ast::Expr) -> Option<Vec<&'ast str>> {
        let single = std::slice::from_ref(expr);
        let elements = match expr {
            ast::Expr::List(list) => list.elts.as_slice(),
            // pandas reads a tuple as the name of one column.
            ast::Expr::Tuple(tuple) if self.library == ObjectLibrary::Polars => {
                tuple.elts.as_slice()
            }
            _ => single,
        };
        self.string_keys(elements)
    }

    /// Reads the keys of `select("a", "b")` or `group_by(["a", "b"])`.
    fn positional_keys(&self, arguments: &'ast ast::Arguments) -> Option<Vec<&'ast str>> {
        match &*arguments.args {
            [only] => self.key_list(only),
            many => self.string_keys(many),
        }
    }

    fn string_keys(&self, elements: &'ast [ast::Expr]) -> Option<Vec<&'ast str>> {
        let keys: Vec<&str> = elements
            .iter()
            .map(|element| {
                let key = element.as_string_literal_expr()?.value.to_str();
                let is_pattern = self.library == ObjectLibrary::Polars
                    && key.starts_with('^')
                    && key.ends_with('$');
                (!is_pattern).then_some(key)
            })
            .collect::<Option<_>>()?;
        (!keys.is_empty()).then_some(keys)
    }
}

/// Whether every column that `assign` or `with_columns` writes has a known name outside the keys.
fn writes_no_key(arguments: &ast::Arguments, query: Query<'_, '_>) -> bool {
    let alias_of = |expr: &ast::Expr| {
        let (_, "alias", arguments) = method_call(expr)? else {
            return None;
        };
        let name = arguments.find_argument_value("name", 0)?;
        Some(!query.contains(name.as_string_literal_expr()?.value.to_str()))
    };
    arguments
        .args
        .iter()
        .all(|argument| alias_of(argument).unwrap_or(false))
        && arguments
            .keywords
            .iter()
            .all(|keyword| keyword.arg.as_ref().is_some_and(|arg| !query.contains(arg)))
}

fn method_parts(call: &ast::ExprCall) -> Option<(&ast::Expr, &str, &ast::Arguments)> {
    let attr = call.func.as_attribute_expr()?;
    Some((&attr.value, attr.attr.as_str(), &call.arguments))
}

fn method_call(expr: &ast::Expr) -> Option<(&ast::Expr, &str, &ast::Arguments)> {
    method_parts(expr.as_call_expr()?)
}

/// Splits `frame["k"]` into the frame and its one key.
fn column_of(expr: &ast::Expr) -> Option<(&ast::Expr, Vec<&str>)> {
    let subscript = expr.as_subscript_expr()?;
    let key = subscript.slice.as_string_literal_expr()?.value.to_str();
    Some((&subscript.value, vec![key]))
}

/// Match only accessors with a one-dimensional result. In particular,
/// `dt.components`, `str.split(expand=True)` and `style.data` can produce frames.
fn column_frame(expr: &ast::Expr) -> Option<&ast::ExprName> {
    match expr {
        ast::Expr::Attribute(attr) if attr.value.is_attribute_expr() => {
            const FIELDS: &[&str] = &[
                "year",
                "month",
                "day",
                "hour",
                "minute",
                "second",
                "date",
                "time",
                "dayofweek",
                "weekday",
                "dayofyear",
                "quarter",
                "days",
                "seconds",
            ];
            let accessor = attr.value.as_attribute_expr()?;
            if accessor.attr.as_str() != "dt" || !FIELDS.contains(&attr.attr.as_str()) {
                return None;
            }
            column_frame(&accessor.value)
        }
        ast::Expr::Call(_) => {
            const STR_METHODS: &[&str] = &[
                "len",
                "lower",
                "upper",
                "strip",
                "lstrip",
                "rstrip",
                "startswith",
                "endswith",
                "contains",
                "match",
                "fullmatch",
                "casefold",
                "capitalize",
                "title",
                "replace",
            ];
            let (receiver, method, _) = method_call(expr)?;
            if let Some(accessor) = receiver.as_attribute_expr()
                && accessor.attr.as_str() == "str"
                && STR_METHODS.contains(&method)
            {
                return column_frame(&accessor.value);
            }
            COLUMN_METHODS
                .contains(&method)
                .then(|| column_frame(receiver))
                .flatten()
        }
        _ => direct_column(expr),
    }
}

fn direct_column(expr: &ast::Expr) -> Option<&ast::ExprName> {
    match expr {
        ast::Expr::Subscript(subscript) if subscript.slice.is_string_literal_expr() => {
            subscript.value.as_name_expr()
        }
        ast::Expr::Attribute(attr) => {
            const NON_COLUMNS: &[&str] = &[
                "style", "shape", "attrs", "flags", "T", "values", "iloc", "loc", "iat", "at",
                "axes", "columns", "dtypes",
            ];
            if attr.attr.starts_with('_') || NON_COLUMNS.contains(&attr.attr.as_str()) {
                return None;
            }
            attr.value.as_name_expr()
        }
        _ => None,
    }
}

fn is_literal_bool(expr: &ast::Expr, expected: bool) -> bool {
    expr.as_boolean_literal_expr()
        .is_some_and(|literal| literal.value == expected)
}

fn ends_control_flow(body: &[ast::Stmt]) -> bool {
    matches!(
        body.last(),
        Some(ast::Stmt::Raise(_) | ast::Stmt::Return(_))
    )
}
