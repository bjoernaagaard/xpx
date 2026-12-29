//! Proves that the join keys of a pandas or Polars frame are unique.
//!
//! The proof starts at a join and works backwards. `ty` supplies the definitions that reach each
//! frame variable, [`FileFacts`] rejects frames that something may have changed since, and this
//! module knows which frame operations create, keep or end key uniqueness. Anything it does not
//! recognize ends the proof.

use std::cell::Cell;

use ruff_python_ast as ast;
use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::FxHashSet;
use ty_python_core::definition::{Definition, DefinitionKind};
use ty_python_core::narrowing_constraints::{NarrowingConstraints, ScopedNarrowingConstraint};
use ty_python_core::predicate::PredicateNode;
use ty_python_core::reachability_constraints::ScopedReachabilityConstraintId as Constraint;
use ty_python_core::scope::NodeWithScopeKind;
use ty_python_core::{BindingWithConstraintsIterator, UseDefMap, semantic_index};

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
/// literals, or passes arguments that this proof does not understand, such as `**kwargs`.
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
    if has_suppressible_exit(facts, call) {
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

/// `ty` does not place an exception checkpoint on every expression evaluated while
/// leaving a block. For example, formatting a value during `return` can raise, and
/// an enclosing manager can then resume execution with a binding absent from the CFG.
fn has_suppressible_exit(facts: &FileFacts<'_, '_, '_>, call: &ast::ExprCall) -> bool {
    struct Exits {
        before: ruff_text_size::TextSize,
        in_with: bool,
        found: bool,
    }

    impl<'ast> StatementVisitor<'ast> for Exits {
        fn visit_stmt(&mut self, stmt: &'ast ast::Stmt) {
            if self.found || stmt.start() >= self.before {
                return;
            }
            match stmt {
                ast::Stmt::ClassDef(_) | ast::Stmt::FunctionDef(_) => {}
                ast::Stmt::With(block) => {
                    let outer = std::mem::replace(&mut self.in_with, true);
                    self.visit_body(&block.body);
                    self.in_with = outer;
                }
                // A later statement can affect a join in the next iteration.
                ast::Stmt::For(_) | ast::Stmt::While(_) => {
                    self.before = self.before.max(stmt.end());
                    walk_stmt(self, stmt);
                }
                ast::Stmt::Return(_)
                | ast::Stmt::Raise(_)
                | ast::Stmt::Break(_)
                | ast::Stmt::Continue(_) => {
                    self.found = self.in_with && stmt.end() <= self.before;
                }
                _ => walk_stmt(self, stmt),
            }
        }
    }

    let parsed = facts.parsed();
    let mut exits = Exits {
        before: call.start(),
        in_with: false,
        found: false,
    };
    for (_, scope) in facts.provider().model().ancestor_scopes(call.into()) {
        match scope.node() {
            NodeWithScopeKind::Module => exits.visit_body(&parsed.syntax().body),
            NodeWithScopeKind::Function(function) => exits.visit_body(&function.node(parsed).body),
            NodeWithScopeKind::Class(class) => exits.visit_body(&class.node(parsed).body),
            _ => continue,
        }
        break;
    }
    exits.found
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

/// Column methods that return one column of the same length.
const COLUMN_METHODS: &[&str] = &[
    "abs",
    "astype",
    "clip",
    "contains",
    "endswith",
    "fillna",
    "len",
    "lower",
    "round",
    "startswith",
    "strip",
    "upper",
];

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

    fn local_definitions(&self, name: &ast::ExprName) -> Option<Vec<Definition<'db>>> {
        let definitions = self.facts.local_definitions(name)?;
        (!self.has_suppressed_binding(name, &definitions, None)).then_some(definitions)
    }

    /// An unknown `__exit__` can suppress an exception even when `ty` assumes it propagates.
    /// Inspect the unfiltered bindings at this read, including paths through a loop back edge.
    /// An explicit guard can establish uniqueness afresh after a context manager exits.
    fn has_suppressed_binding(
        &self,
        name: &ast::ExprName,
        reported: &[Definition<'db>],
        guard: Option<TextRange>,
    ) -> bool {
        let provider = self.facts.provider();
        let db = provider.db();
        let index = semantic_index(db, provider.program_file());
        let Some(use_id) = index.try_expression_use_id(name.into()) else {
            return true;
        };
        let Some(scope) = provider.model().scope(name.into()) else {
            return true;
        };
        let map = index.use_def_map(db, scope);
        let checked = guard.map(|at| (at, name.range()));
        if self.bindings_may_change(map, map.bindings_at_use(use_id), reported, checked) {
            return true;
        }
        // A captured name is read in the inner scope but its writes live in the owner.
        reported.iter().any(|&definition| {
            if definition.program_file(db) != provider.program_file() {
                return true;
            }
            let owner = definition.file_scope(db);
            if owner == scope {
                return false;
            }
            let map = index.use_def_map(db, owner);
            let place = definition.place(db);
            self.bindings_may_change(map, map.end_of_scope_bindings(place), reported, None)
                || self.bindings_may_change(map, map.reachable_bindings(place), reported, None)
        })
    }

    fn bindings_may_change(
        &self,
        map: &UseDefMap<'db>,
        rows: BindingWithConstraintsIterator<'_, 'db>,
        reported: &[Definition<'db>],
        guard: Option<(TextRange, TextRange)>,
    ) -> bool {
        let db = self.facts.provider().db();
        let mut pending = Vec::new();
        for row in rows {
            let narrowing = &row.narrowing_constraint;
            let graph = narrowing.narrowing_constraints();
            let definition = row.binding.definition();
            // A fresh guard also checks the hidden alternatives that reached it.
            // Validate their origin below, independently of the normal path's type.
            if (guard.is_none() || definition.is_some_and(|def| reported.contains(&def)))
                && self.narrowed_by_suppression(map, graph, narrowing.constraint())
            {
                return true;
            }
            if let Some(definition) = definition {
                pending.push((definition, row.reachability_constraint, graph, false));
            }
        }
        let mut visited = FxHashSet::default();
        while let Some((definition, constraint, graph, inherited)) = pending.pop() {
            if reported.contains(&definition) {
                continue;
            }
            let suppressed = inherited || self.depends_on_suppression(map, constraint);
            if let DefinitionKind::LoopHeader(header) = definition.kind(db) {
                if visited.insert((definition, suppressed)) {
                    for row in map
                        .loop_header(header.loop_header_id())
                        .bindings_for_place(header.place())
                    {
                        if self.narrowed_by_suppression(map, graph, row.narrowing_constraint()) {
                            return true;
                        }
                        if let Some(source) = map.definition(row.binding()).definition() {
                            pending.push((
                                source,
                                row.reachability_constraint(),
                                graph,
                                suppressed,
                            ));
                        }
                    }
                }
                continue;
            }
            if suppressed
                && guard.is_none_or(|(checked, at)| {
                    self.facts.rebinds_between(&[definition], checked, at)
                        || self.facts.binds_shared_object(definition)
                        || self
                            .facts
                            .definition_value(definition)
                            .is_none_or(|value| self.facts.is_foreign_frame(value, self.library))
                })
            {
                return true;
            }
        }
        false
    }

    /// The binding can be unchanged while an exception path hides a member of its type union.
    fn narrowed_by_suppression(
        &self,
        map: &UseDefMap<'db>,
        graph: &NarrowingConstraints,
        root: ScopedNarrowingConstraint,
    ) -> bool {
        if root.is_terminal() {
            return false;
        }
        let mut pending = vec![root];
        let mut seen = FxHashSet::default();
        while let Some(id) = pending.pop() {
            if id.is_terminal() || !seen.insert(id) {
                continue;
            }
            if !self.take_step() {
                return true;
            }
            let node = graph.get_interior_node(id);
            if matches!(
                map.predicates()[node.atom].node,
                PredicateNode::ContextManagerSuppresses { .. }
                    | PredicateNode::FinallyNormalPathImpossible { .. }
            ) {
                return true;
            }
            pending.extend([node.if_true, node.if_false, node.if_uncertain]);
        }
        false
    }

    /// Check all three branches of each `ty` reachability constraint without evaluating predicates.
    fn depends_on_suppression(&self, map: &UseDefMap<'db>, root: Constraint) -> bool {
        let mut pending = vec![root];
        let mut seen = FxHashSet::default();
        while let Some(id) = pending.pop() {
            if matches!(
                id,
                Constraint::ALWAYS_TRUE | Constraint::ALWAYS_FALSE | Constraint::AMBIGUOUS
            ) || !seen.insert(id)
            {
                continue;
            }
            if !self.take_step() {
                return true;
            }
            let node = map.reachability_constraints().get_interior_node(id);
            match map.predicates()[node.atom()].node {
                PredicateNode::ContextManagerSuppresses { .. } => return true,
                PredicateNode::FinallyNormalPathImpossible { continuation, .. } => {
                    pending.push(continuation);
                }
                _ => {}
            }
            pending.extend([node.if_true(), node.if_false(), node.if_ambiguous()]);
        }
        false
    }

    fn name_is_unique(&self, name: &'ast ast::ExprName, query: Query<'_, 'ast>) -> bool {
        let Some(definitions) = self.facts.local_definitions(name) else {
            return false;
        };
        if query.place == KeyPlace::Columns && self.guard_proves(name, &definitions, query) {
            return true;
        }
        if self.has_suppressed_binding(name, &definitions, None) {
            return false;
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
                    && !self.has_suppressed_binding(name, definitions, Some(checked_at))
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

    fn is_frame_receiver(&self, receiver: &ast::Expr) -> bool {
        if self.facts.is_foreign_frame(receiver, self.library) {
            return false;
        }
        // A loop target is a fresh receiver on each iteration. It need not provide
        // scalar or callable evidence for the operation that establishes uniqueness.
        self.has_stable_inputs(receiver, 0)
            || receiver.as_name_expr().is_some_and(|name| {
                self.local_definitions(name).is_some_and(|definitions| {
                    definitions.iter().all(|def| {
                        matches!(def.kind(self.facts.provider().db()), DefinitionKind::For(_))
                    })
                })
            })
    }

    fn deduplicates(
        &self,
        receiver: &ast::Expr,
        arguments: &'ast ast::Arguments,
        query: Query<'_, 'ast>,
    ) -> bool {
        self.is_frame_receiver(receiver)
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
                self.facts.is_known_callable(expr) && self.has_stable_inputs(expr, 0)
            }
            _ => false,
        }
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
            && self.is_frame_receiver(frame)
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
            && self.is_frame_receiver(frame)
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

    fn is_scalar(&self, expr: &ast::Expr) -> bool {
        self.facts.is_scalar(expr) && self.has_stable_inputs(expr, 0)
    }

    /// A scalar or callable inferred on the normal path can hide another value on a
    /// suppressed path, even when the value is copied to a new name before use.
    fn has_stable_inputs(&self, expr: &ast::Expr, depth: usize) -> bool {
        if depth >= MAX_PROOF_DEPTH || !self.take_step() {
            return false;
        }
        !ast::helpers::any_over_expr(expr, |operand| {
            let Some(name) = operand.as_name_expr() else {
                return false;
            };
            let provider = self.facts.provider();
            let Some((definitions, complete, crosses_scope)) =
                provider.raw_reaching_definitions(name)
            else {
                return true;
            };
            crosses_scope
                || (!complete && !definitions.is_empty())
                || self.has_suppressed_binding(name, &definitions, None)
                || definitions.into_iter().any(|definition| {
                    if let Some(value) = self.facts.definition_value(definition) {
                        return !self.has_stable_inputs(value, depth + 1);
                    }
                    !matches!(
                        definition.kind(provider.db()),
                        DefinitionKind::Parameter(_)
                            | DefinitionKind::Class(_)
                            | DefinitionKind::Function(_)
                            | DefinitionKind::Import(_)
                            | DefinitionKind::ImportFrom(_)
                    )
                })
        })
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
        self.is_scalar(value)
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
            _ => column_frame(expr).is_some_and(|name| name.id == frame) || self.is_scalar(expr),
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
            && self.has_stable_inputs(expr, 0)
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
            _ => self.is_scalar(expr),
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
            && (self.flat_when_nonempty(frame, mask.range(), 0)
                || peer.is_some_and(|(other, at)| self.flat_when_nonempty(other, at, 0)))
    }

    /// Positive evidence for a single column level. A uniqueness guard says nothing about
    /// column depth, and a write to `columns` invalidates even a known producer.
    fn flat_when_nonempty(&self, expr: &'ast ast::Expr, at: TextRange, depth: usize) -> bool {
        if depth >= MAX_PROOF_DEPTH || !self.take_step() {
            return false;
        }
        match expr {
            ast::Expr::Name(name) => self.local_definitions(name).is_some_and(|definitions| {
                definitions.into_iter().all(|definition| {
                    self.facts
                        .definition_value(definition)
                        .is_some_and(|value| {
                            self.is_undisturbed(name, value.range(), at)
                                && self.flat_when_nonempty(value, value.range(), depth + 1)
                        })
                })
            }),
            ast::Expr::If(branch) => {
                self.flat_when_nonempty(&branch.body, at, depth + 1)
                    && self.flat_when_nonempty(&branch.orelse, at, depth + 1)
            }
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
                    && self.flat_when_nonempty(frame, at, depth + 1)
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
                        return self.is_frame_receiver(receiver)
                            && args
                                .find_argument_value("subset", 0)
                                .is_some_and(|subset| self.key_list(subset).is_some());
                    }
                    "agg" | "aggregate" => {
                        return matches!(method_call(receiver), Some((frame, "groupby", _))
                            if self.is_frame_receiver(frame))
                            && self.flat_aggregation(args);
                    }
                    "assign" => self.assign_adds_no_rows(args),
                    "reset_index" | "drop" | "dropna" => true,
                    _ => PANDAS_ROW_METHODS.contains(&method),
                };
                preserves && self.flat_when_nonempty(receiver, at, depth + 1)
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
        let Some(seen) = self.local_definitions(source) else {
            return false;
        };
        let (start, end) = if source.start() < frame.start() {
            (source.range(), frame.range())
        } else {
            (frame.range(), source.range())
        };
        self.local_definitions(frame).as_ref() == Some(&seen)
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
                    is_column(base) || self.is_scalar(operand)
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
                            args.find_argument_value(bound, pos)
                                .is_some_and(|value| is_column(value) || self.is_scalar(value))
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
            ast::Expr::Name(name) => self.local_definitions(name).is_some_and(|definitions| {
                definitions.iter().all(|&definition| {
                    self.facts
                        .definition_value(definition)
                        .is_some_and(|value| {
                            value.end() <= frame.start()
                                && self.is_undisturbed(name, value.range(), name.range())
                                && self.is_row_mask(value, frame, depth + 1)
                        })
                })
            }),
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

/// Frame read by a column expression such as `df["v"]`, `df.v` or `df["v"].str.len()`.
fn column_frame(expr: &ast::Expr) -> Option<&ast::ExprName> {
    match expr {
        ast::Expr::Subscript(subscript) if subscript.slice.is_string_literal_expr() => {
            subscript.value.as_name_expr()
        }
        ast::Expr::Attribute(attr) if attr.value.is_name_expr() => {
            if attr.attr.starts_with('_')
                || matches!(attr.attr.as_str(), "T" | "values" | "iloc" | "loc")
            {
                return None;
            }
            attr.value.as_name_expr()
        }
        // An array broadcasts against a two-dimensional array. `dt.components` is a frame.
        ast::Expr::Attribute(attr)
            if !attr.attr.starts_with('_')
                && !matches!(attr.attr.as_str(), "array" | "components" | "values") =>
        {
            column_frame(&attr.value)
        }
        ast::Expr::Call(_) => {
            let (receiver, method, _) = method_call(expr)?;
            COLUMN_METHODS
                .contains(&method)
                .then(|| column_frame(receiver))
                .flatten()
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
