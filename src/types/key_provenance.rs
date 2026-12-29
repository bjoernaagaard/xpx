//! Proves that the join keys of a pandas or Polars frame are unique.
//!
//! The proof starts at a join and works backwards. `ty` supplies the definitions that reach each
//! frame variable, [`FileFacts`] rejects frames that something may have changed since, and this
//! module knows which frame operations create, keep or end key uniqueness. Anything it does not
//! recognize ends the proof.

use std::cell::Cell;

use ruff_python_ast as ast;
use ruff_text_size::{Ranged, TextRange};
use ty_python_core::definition::Definition;

use crate::types::facts::{FileFacts, ObjectLibrary};
use crate::types::provenance::has_star_or_kw_spread;
use crate::types::provider::{ProbeId, TypeProvider, TypeUncertainty};

/// Upper bound on expressions visited for one join.
const MAX_PROOF_STEPS: usize = 128;
const MAX_PROOF_DEPTH: usize = 16;

/// Which rows of a join its key proof covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JoinKeyEvidence {
    pub left_unique: bool,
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
/// A frame that arrives with several column levels, for example as a parameter, is not recognized.
/// `df[df["v"] > 0]` then replaces keys with `NaN` instead of dropping rows.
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
    Some(JoinKeyEvidence {
        left_unique: proof.is_unique(join.left, Query::columns(&join.left_keys, at)),
        right_unique: proof.is_unique(join.right, Query::columns(&join.right_keys, at)),
        kind: join.kind,
    })
}

/// Suppression is narrower than the general provenance query. In particular,
/// do not reason about exception handlers or arbitrary context managers.
pub(crate) fn pandas_merge_keys_proven<'ast>(
    facts: &FileFacts<'_, '_, 'ast>,
    call: &'ast ast::ExprCall,
    left: &'ast ast::Expr,
    is_function: bool,
) -> bool {
    if facts.has_exception_path(call.range()) {
        return false;
    }
    let proof = KeyProof {
        facts,
        library: ObjectLibrary::Pandas,
        steps_left: Cell::new(MAX_PROOF_STEPS),
    };
    let Some(join) = proof.join_arguments(&call.arguments, left, is_function) else {
        return false;
    };
    if join.kind == JoinKind::Dynamic {
        return false;
    }
    let left = proof.eligible_pandas_input(join.left);
    let right = proof.eligible_pandas_input(join.right);
    let unique = |frame: &'ast ast::Expr, keys: &[&'ast str], input, peer| {
        let query = Query::columns(keys, call.range());
        // A projected, deduplicated peer with rows has complete string
        // labels. pandas requires equal column depths in an inner merge.
        // Without this witness a bracket mask could be a frame, replacing
        // keys with NaN rather than selecting rows.
        let eligible = match input {
            Some(PandasInput::Plain | PandasInput::ProjectedDedup) => true,
            Some(PandasInput::Masked) => {
                join.kind == JoinKind::Inner && matches!(peer, Some(PandasInput::ProjectedDedup))
            }
            // A guard checks the current binding itself, independently of
            // how it was produced. Never carry it through an unknown step.
            None => {
                return frame.as_name_expr().is_some_and(|name| {
                    !facts.is_foreign_frame(frame, ObjectLibrary::Pandas)
                        && facts.local_definitions(name).is_some_and(|defs| {
                            defs.len() == 1 && proof.guard_proves(name, &defs, query)
                        })
                });
            }
        };
        eligible && proof.is_unique(frame, query)
    };
    (join.kind == JoinKind::Left || unique(join.left, &join.left_keys, left, right))
        && (join.kind == JoinKind::Right || unique(join.right, &join.right_keys, right, left))
}

#[derive(Clone, Copy)]
enum PandasInput {
    Plain,
    ProjectedDedup,
    Masked,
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
}

impl<'q, 'ast> Query<'q, 'ast> {
    fn columns(keys: &'q [&'ast str], at: TextRange) -> Self {
        Self {
            keys,
            place: KeyPlace::Columns,
            at,
            depth: 0,
        }
    }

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
            ast::Expr::Call(call) => self.call_is_unique(call, query),
            ast::Expr::Subscript(subscript) => self.subscript_is_unique(subscript, query),
            ast::Expr::If(conditional) => {
                self.is_unique(&conditional.body, query)
                    && self.is_unique(&conditional.orelse, query)
            }
            _ => false,
        }
    }

    /// Whitelist shapes, not method chains that merely lack a known invalidator.
    /// The ordinary proof still checks the exact keys, mutations and guards.
    fn eligible_pandas_input(&self, mut expr: &'ast ast::Expr) -> Option<PandasInput> {
        let mut masked = false;
        let mut restored_index = false;
        let projected = expr
            .as_subscript_expr()
            .is_some_and(|s| s.slice.is_list_expr());
        for _ in 0..MAX_PROOF_DEPTH {
            match expr {
                ast::Expr::Name(name) => {
                    let defs = self.facts.local_definitions(name)?;
                    let [def] = defs.as_slice() else {
                        return None;
                    };
                    let Some(value) = self.facts.definition_value(*def) else {
                        return (!masked
                            && matches!(
                                def.kind(self.facts.provider().db()),
                                ty_python_core::definition::DefinitionKind::Parameter(_)
                            ))
                        .then_some(PandasInput::Plain);
                    };
                    expr = value;
                }
                ast::Expr::Subscript(s) if s.slice.is_list_expr() && !masked => expr = &s.value,
                ast::Expr::Subscript(s) if !masked && s.slice.is_compare_expr() => {
                    masked = true;
                    expr = &s.value;
                }
                ast::Expr::Call(call) => {
                    let (receiver, method, args) = method_parts(call)?;
                    match method {
                        "drop_duplicates" if !masked && !restored_index => {
                            return self.pandas_source(receiver).then_some(if projected {
                                PandasInput::ProjectedDedup
                            } else {
                                PandasInput::Plain
                            });
                        }
                        "merge" if !masked => {
                            let join = self.parse_join(call)?;
                            return (join.validated_one_to_one && join.kind == JoinKind::Inner)
                                .then_some(PandasInput::Plain);
                        }
                        "head" | "sort_values" | "copy" if !masked => expr = receiver,
                        "reset_index"
                            if !restored_index
                                && (args.is_empty()
                                    || (args.len() == 1
                                        && args.find_keyword("name").is_some())) =>
                        {
                            restored_index = true;
                            expr = receiver;
                        }
                        "sum" | "min" | "max" | "mean" | "count" | "size" if args.is_empty() => {
                            return self.pandas_group_input(receiver, masked);
                        }
                        "agg" | "aggregate" if !masked => {
                            return self.pandas_group_input(receiver, false);
                        }
                        _ => return None,
                    }
                }
                _ => return None,
            }
        }
        None
    }

    fn pandas_group_input(&self, receiver: &'ast ast::Expr, masked: bool) -> Option<PandasInput> {
        let group = match receiver {
            ast::Expr::Subscript(selection)
                if selection.slice.is_string_literal_expr() || !masked =>
            {
                &*selection.value
            }
            _ if masked => return None,
            _ => receiver,
        };
        let (source, "groupby", _) = method_call(group)? else {
            return None;
        };
        self.pandas_source(source).then_some(if masked {
            PandasInput::Masked
        } else {
            PandasInput::Plain
        })
    }

    fn pandas_source(&self, expr: &'ast ast::Expr) -> bool {
        let expr = match expr {
            ast::Expr::Subscript(s)
                if s.slice.is_list_expr() && self.key_list(&s.slice).is_some() =>
            {
                &*s.value
            }
            _ => expr,
        };
        let expr = if let ast::Expr::Name(name) = expr {
            let Some(defs) = self.facts.local_definitions(name) else {
                return false;
            };
            let [def] = defs.as_slice() else {
                return false;
            };
            let origin = def
                .focus_range(self.facts.provider().db(), self.facts.parsed())
                .range();
            if !self.is_undisturbed(name, origin, name.range()) {
                return false;
            }
            if matches!(
                def.kind(self.facts.provider().db()),
                ty_python_core::definition::DefinitionKind::Parameter(_)
            ) {
                return true;
            }
            let Some(value) = self.facts.definition_value(*def) else {
                return false;
            };
            value
        } else {
            expr
        };
        let Some(call) = expr.as_call_expr() else {
            return false;
        };
        let Some(member) = self.facts.provider().library_member(&call.func, "pandas") else {
            return false;
        };
        if matches!(
            member.as_str(),
            "read_csv"
                | "read_table"
                | "read_parquet"
                | "read_excel"
                | "read_feather"
                | "read_json"
                | "read_sql"
        ) {
            return !has_star_or_kw_spread(&call.arguments)
                && ["chunksize", "iterator", "squeeze"]
                    .iter()
                    .all(|key| call.arguments.find_keyword(key).is_none());
        }
        let Some(ast::Expr::Dict(dict)) = call.arguments.find_argument_value("data", 0) else {
            return false;
        };
        member == "DataFrame"
            && call.arguments.len() == 1
            && !dict.items.is_empty()
            && dict.items.iter().all(|item| {
                item.key
                    .as_ref()
                    .is_some_and(ast::Expr::is_string_literal_expr)
            })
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
                        && arguments
                            .keywords
                            .iter()
                            .all(|keyword| self.adds_no_rows(&keyword.value))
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
            ast::Expr::Name(_) | ast::Expr::Attribute(_) => self.facts.is_known_callable(expr),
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
        query: Query<'_, 'ast>,
    ) -> bool {
        let slice = subscript.slice.as_ref();
        if let ast::Expr::Attribute(indexer) = subscript.value.as_ref() {
            let selects_rows = match indexer.attr.as_str() {
                "loc" => slice.is_slice_expr() || self.filters_rows(slice, &indexer.value),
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
                self.library == ObjectLibrary::Pandas && self.filters_rows(slice, &subscript.value)
            }
        };
        keeps_keys && self.is_unique(&subscript.value, query)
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
            _ => is_column(expr, frame) || self.facts.is_scalar(expr),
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

    fn filters_rows(&self, mask: &'ast ast::Expr, frame: &'ast ast::Expr) -> bool {
        self.is_row_mask(mask, frame, 0) && !self.may_have_column_levels(frame, &mut Vec::new())
    }

    /// Whether `expr` derives from a call that can give a pandas frame several column levels. Then
    /// `df["v"]` is a frame, and no guard on the keys makes `df["v"] > 0` a row filter.
    fn may_have_column_levels(
        &self,
        expr: &'ast ast::Expr,
        visited: &mut Vec<Definition<'db>>,
    ) -> bool {
        if expr.is_literal_expr() {
            return false;
        }
        if !self.take_step() {
            return true;
        }
        match expr {
            ast::Expr::Name(name) => {
                let definitions = self.facts.local_definitions(name).unwrap_or_default();
                definitions.into_iter().any(|definition| {
                    if visited.contains(&definition) {
                        return false;
                    }
                    visited.push(definition);
                    self.facts
                        .definition_value(definition)
                        .is_some_and(|value| self.may_have_column_levels(value, visited))
                })
            }
            ast::Expr::Call(call) => {
                let arguments = &call.arguments;
                let adds_levels = method_parts(call).is_some_and(|(receiver, method, _)| {
                    let has_levels = match method {
                        "agg" | "aggregate" => match arguments.find_argument_value("func", 0) {
                            Some(ast::Expr::Dict(dict)) => !dict
                                .items
                                .iter()
                                .all(|item| self.reduces_groups(&item.value)),
                            function => function.is_some_and(|f| !self.reduces_groups(f)),
                        },
                        "concat" => arguments.find_keyword("axis").is_some(),
                        _ => matches!(
                            method,
                            "crosstab" | "describe" | "ohlc" | "pivot" | "pivot_table" | "unstack"
                        ),
                    };
                    has_levels || self.may_have_column_levels(receiver, visited)
                });
                let keywords = arguments.keywords.iter().map(|keyword| &keyword.value);
                adds_levels
                    || arguments
                        .args
                        .iter()
                        .chain(keywords)
                        .any(|value| self.may_have_column_levels(value, visited))
            }
            ast::Expr::Subscript(subscript) => {
                self.may_have_column_levels(&subscript.value, visited)
            }
            ast::Expr::Attribute(attr) => self.may_have_column_levels(&attr.value, visited),
            ast::Expr::If(branches) => [&branches.body, &branches.orelse]
                .into_iter()
                .any(|branch| self.may_have_column_levels(branch, visited)),
            ast::Expr::List(list) => list
                .elts
                .iter()
                .any(|element| self.may_have_column_levels(element, visited)),
            _ => false,
        }
    }

    /// Whether `expr` is a boolean column computed from `frame`. A boolean frame is not a row
    /// filter: `df[df > 1]` keeps every row and replaces values, keys included, with NaN.
    fn is_row_mask(&self, expr: &'ast ast::Expr, frame: &ast::Expr, depth: usize) -> bool {
        let Some(frame_name) = frame.as_name_expr().map(|name| name.id.as_str()) else {
            return false;
        };
        if depth >= MAX_PROOF_DEPTH || !self.take_step() {
            return false;
        }
        match expr {
            ast::Expr::Compare(compare) => {
                // A comparison with a frame or a two-dimensional array is not a row filter.
                let has_one_dimension = |operand: &ast::Expr| {
                    let base = match method_call(operand) {
                        Some((column, method, _))
                            if PANDAS_AGGREGATIONS.contains(&method)
                                || matches!(method, "quantile" | "shift") =>
                        {
                            column
                        }
                        _ => operand,
                    };
                    is_column(base, frame_name) || self.facts.is_scalar(operand)
                };
                compare.operands.iter().any(|e| is_column(e, frame_name))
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
            ast::Expr::Call(_) => method_call(expr).is_some_and(|(receiver, method, _)| {
                method == "duplicated"
                    || (matches!(
                        method,
                        "between" | "isin" | "isna" | "isnull" | "notna" | "notnull"
                    ) && is_column(receiver, frame_name))
            }),
            ast::Expr::Name(name) => {
                self.facts
                    .local_definitions(name)
                    .is_some_and(|definitions| {
                        definitions.iter().all(|&definition| {
                            self.facts
                                .definition_value(definition)
                                .is_some_and(|value| {
                                    self.is_undisturbed(name, value.range(), name.range())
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
        if !is_method {
            return None;
        }
        let is_function = self
            .facts
            .provider()
            .library_member(&call.func, self.library.root())
            .is_some();
        // `pd.merge(left, right, how, on)` takes the left frame first.
        let left = if is_function {
            arguments.find_argument_value("left", 0)?
        } else {
            receiver
        };
        self.join_arguments(arguments, left, is_function)
    }

    fn join_arguments(
        &self,
        arguments: &'ast ast::Arguments,
        left: &'ast ast::Expr,
        is_function: bool,
    ) -> Option<Join<'ast>> {
        if has_star_or_kw_spread(arguments) {
            return None;
        }
        let offset = usize::from(is_function);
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

fn is_name(expr: &ast::Expr, expected: &str) -> bool {
    matches!(expr, ast::Expr::Name(name) if name.id.as_str() == expected)
}

/// Whether `expr` reads one column of the variable `frame`, such as `df["v"]`, `df.v` or
/// `df["v"].str.len()`.
fn is_column(expr: &ast::Expr, frame: &str) -> bool {
    let is_frame = |base: &ast::Expr| is_name(base, frame);
    match expr {
        ast::Expr::Subscript(subscript) => {
            subscript.slice.is_string_literal_expr() && is_frame(&subscript.value)
        }
        ast::Expr::Attribute(attr) if is_frame(&attr.value) => {
            !matches!(attr.attr.as_str(), "T" | "values" | "iloc" | "loc")
        }
        // An array, unlike a `Series`, broadcasts against a two-dimensional array.
        // `dt.components` is a frame.
        ast::Expr::Attribute(attr) => {
            !matches!(attr.attr.as_str(), "array" | "components" | "values")
                && is_column(&attr.value, frame)
        }
        ast::Expr::Call(_) => method_call(expr).is_some_and(|(receiver, method, _)| {
            COLUMN_METHODS.contains(&method) && is_column(receiver, frame)
        }),
        _ => false,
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
