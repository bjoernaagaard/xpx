//! Per-file facts shared by the domain helpers: the call index, the control-flow layout, and what
//! can happen to a local object between the point that proves a fact and the point that uses it.
//!
//! `ty` answers which definitions reach a name. It does not model writes into the object a name
//! holds, so this module finds the uses that may change, share or leak that object.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use ruff_db::parsed::ParsedModuleRef;
use ruff_python_ast as ast;
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_text_size::{Ranged, TextRange, TextSize};
use rustc_hash::FxHashMap;
use ty_python_core::definition::{Definition, DefinitionKind};
use ty_python_semantic::types::Type;

use crate::types::provenance::{ModuleCallIndex, has_star_or_kw_spread};
use crate::types::provider::{
    ProbeId, TyTypeProvider, TypeProvider, TypeUncertainty, same_file_definition_value,
};

/// Library whose objects a query is about. It decides which operations leave an object unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ObjectLibrary {
    Pandas,
    Polars,
    Numpy,
}

/// Lazily computed facts for one parsed file. Build it once per file and share it between rules.
pub struct FileFacts<'a, 'db, 'ast> {
    provider: &'a TyTypeProvider<'db>,
    parsed: &'ast ParsedModuleRef,
    call_index: OnceCell<ModuleCallIndex<'ast>>,
    layout: OnceCell<FileLayout<'ast>>,
    has_numpy_member_assignment: OnceCell<bool>,
    has_polars_api_write: OnceCell<bool>,
    pandas_shadowed: OnceCell<bool>,
    disturbances: RefCell<FxHashMap<DisturbanceKey<'ast>, Rc<[Disturbance]>>>,
}

/// Scope range, variable name and library.
type DisturbanceKey<'ast> = (TextRange, &'ast str, ObjectLibrary);

/// How a use may invalidate a fact about an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum DisturbanceKind {
    /// A shallow copy shares nested elements of a Python sequence, but not array data.
    SequenceAlias,
    /// A diagonal can expose its input matrix via the returned view's base.
    DiagonalView,
    /// Another name, container or view may now refer to the object.
    Aliased,
    /// The contents may have changed, directly or in a call that receives the object.
    Mutated,
    /// The shape or dtype may have changed in place.
    Reshaped,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Disturbance {
    pub(crate) kind: DisturbanceKind,
    pub(crate) at: TextSize,
    /// The use sits in a nested function or class, so it can run at any time.
    pub(crate) deferred: bool,
}

/// Control-flow layout of a file.
#[derive(Default)]
struct FileLayout<'ast> {
    functions: Vec<&'ast ast::StmtFunctionDef>,
    suites: Vec<TextRange>,
    loops: Vec<TextRange>,
    /// First point where a failed assignment or guard might not abort execution.
    exception_paths: FxHashMap<TextRange, TextSize>,
    /// `assert` and `if` statements by the range of their function or module.
    guards: FxHashMap<TextRange, Vec<Guard<'ast>>>,
    scope: TextRange,
    suite: TextRange,
}

struct Guard<'ast> {
    stmt: &'ast ast::Stmt,
    /// The block that holds the statement. A later statement in it runs after the guard.
    suite: TextRange,
}

impl<'ast> Visitor<'ast> for FileLayout<'ast> {
    fn visit_body(&mut self, body: &'ast [ast::Stmt]) {
        let Some(suite) = body_range(body) else {
            return;
        };
        self.suites.push(suite);
        let outer = std::mem::replace(&mut self.suite, suite);
        for stmt in body {
            self.visit_stmt(stmt);
        }
        self.suite = outer;
    }

    fn visit_stmt(&mut self, stmt: &'ast ast::Stmt) {
        match stmt {
            ast::Stmt::FunctionDef(function) => {
                self.functions.push(function);
                let outer = std::mem::replace(&mut self.scope, function.range());
                self.visit_body(&function.body);
                self.scope = outer;
                return;
            }
            ast::Stmt::For(_) | ast::Stmt::While(_) => self.loops.push(stmt.range()),
            ast::Stmt::With(_) | ast::Stmt::Try(_) => {
                self.exception_paths
                    .entry(self.scope)
                    .or_insert(stmt.start());
            }
            ast::Stmt::Assert(_) | ast::Stmt::If(_) => {
                let suite = self.suite;
                self.guards
                    .entry(self.scope)
                    .or_default()
                    .push(Guard { stmt, suite });
            }
            _ => {}
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, _: &'ast ast::Expr) {}
}

fn body_range(body: &[ast::Stmt]) -> Option<TextRange> {
    Some(body.first()?.range().cover(body.last()?.range()))
}

impl<'a, 'db, 'ast> FileFacts<'a, 'db, 'ast> {
    pub fn new(provider: &'a TyTypeProvider<'db>, parsed: &'ast ParsedModuleRef) -> Self {
        Self {
            provider,
            parsed,
            call_index: OnceCell::new(),
            layout: OnceCell::new(),
            has_numpy_member_assignment: OnceCell::new(),
            has_polars_api_write: OnceCell::new(),
            pandas_shadowed: OnceCell::new(),
            disturbances: RefCell::new(FxHashMap::default()),
        }
    }

    pub(crate) fn pandas_shadowed(&self) -> bool {
        *self
            .pandas_shadowed
            .get_or_init(|| self.provider.is_shadowed("pandas"))
    }

    pub fn provider(&self) -> &'a TyTypeProvider<'db> {
        self.provider
    }

    pub fn parsed(&self) -> &'ast ParsedModuleRef {
        self.parsed
    }

    pub(crate) fn call_index(&self) -> &ModuleCallIndex<'ast> {
        self.call_index
            .get_or_init(|| ModuleCallIndex::build(self.parsed.syntax()))
    }

    fn layout(&self) -> &FileLayout<'ast> {
        self.layout.get_or_init(|| {
            let mut layout = FileLayout {
                scope: self.parsed.syntax().range(),
                ..FileLayout::default()
            };
            layout.visit_body(&self.parsed.syntax().body);
            layout
        })
    }

    /// `assert` and `if` statements that run before `at` whenever `at` runs.
    pub(crate) fn dominating_guards(&self, at: TextRange) -> impl Iterator<Item = &'ast ast::Stmt> {
        self.layout()
            .guards
            .get(&self.scope_range(at))
            .into_iter()
            .flatten()
            .filter(move |guard| guard.stmt.end() <= at.start() && guard.suite.contains_range(at))
            .map(|guard| guard.stmt)
    }

    pub(crate) fn has_exception_path(&self, at: TextRange) -> bool {
        self.layout()
            .exception_paths
            .get(&self.scope_range(at))
            .is_some_and(|start| *start < at.start())
    }

    /// Range of the function body around `at`, or of the module.
    fn scope_range(&self, at: TextRange) -> TextRange {
        self.enclosing_function(at)
            .map_or_else(|| self.parsed.syntax().range(), Ranged::range)
    }

    /// Returns the innermost function whose body contains `at`. Decorators, annotations and
    /// defaults run in the scope around the function, so they do not count.
    fn enclosing_function(&self, at: TextRange) -> Option<&'ast ast::StmtFunctionDef> {
        let functions = &self.layout().functions;
        // Functions are stored by start, so the last one that contains `at` is the innermost.
        let started = functions.partition_point(|function| function.start() <= at.start());
        functions[..started]
            .iter()
            .rev()
            .copied()
            .find(|function| body_range(&function.body).is_some_and(|body| body.contains_range(at)))
    }

    /// Whether `earlier` always runs before `later` within one pass through their shared block.
    pub(crate) fn dominates(&self, earlier: TextRange, later: TextRange) -> bool {
        earlier.end() <= later.start()
            && self
                .layout()
                .suites
                .iter()
                .filter(|suite| suite.contains_range(earlier))
                .min_by_key(|suite| suite.len())
                .is_some_and(|suite| suite.contains_range(later))
    }

    /// Returns the definitions that reach `name` when `ty` identifies all of them and they all
    /// belong to the scope of this use.
    pub(crate) fn local_definitions(&self, name: &ast::ExprName) -> Option<Vec<Definition<'db>>> {
        let (definitions, all_bindings, crosses_scope) =
            self.provider.raw_reaching_definitions(name)?;
        let db = self.provider.db();
        let scope = self.provider.model().scope(name.into())?;
        let is_local = all_bindings
            && !crosses_scope
            && !definitions.is_empty()
            && definitions
                .iter()
                .all(|definition| definition.file_scope(db) == scope);
        is_local.then_some(definitions)
    }

    /// Returns the value assigned by a plain, non-unpacking definition in this file.
    pub(crate) fn definition_value(&self, definition: Definition<'db>) -> Option<&'ast ast::Expr> {
        let db = self.provider.db();
        let file = self.provider.program_file().file(db);
        same_file_definition_value(db, file, self.parsed, definition)
    }

    /// Returns the most severe disturbance of the object held by `name` that can happen after
    /// `anchor` and before `at` finishes evaluating.
    ///
    /// This covers the text between them, every loop around `at` whose next pass does not go
    /// through `anchor` again, and nested functions, which can run at any time.
    pub(crate) fn disturbance_between(
        &self,
        name: &'ast ast::ExprName,
        library: ObjectLibrary,
        anchor: TextRange,
        at: TextRange,
    ) -> Option<DisturbanceKind> {
        let runs_between = self.runs_between(anchor, at);
        self.disturbances(name, library)
            .iter()
            .filter(|event| event.deferred || runs_between(event.at))
            .map(|event| event.kind)
            .max()
    }

    /// Returns a test for whether the code at an offset can run after `anchor` and before `at`.
    pub(crate) fn runs_between(
        &self,
        anchor: TextRange,
        at: TextRange,
    ) -> impl Fn(TextSize) -> bool {
        let anchor_dominates = self.dominates(anchor, at);
        move |offset| {
            let repeats = || {
                self.layout().loops.iter().any(|range| {
                    // The last pass of a loop that ends before `at` can skip the anchor.
                    let repeats = if range.contains_range(at) {
                        !(anchor_dominates && range.contains_range(anchor))
                    } else {
                        range.contains_range(anchor)
                    };
                    repeats && range.contains_inclusive(offset)
                })
            };
            (offset >= anchor.end() && offset < at.end()) || repeats()
        }
    }

    /// Whether one of `definitions` can rebind its name after `anchor` and before `at`. Equal
    /// reaching definitions do not rule this out, because in a loop both points see all of them.
    pub(crate) fn rebinds_between(
        &self,
        definitions: &[Definition<'db>],
        anchor: TextRange,
        at: TextRange,
    ) -> bool {
        let runs_between = self.runs_between(anchor, at);
        definitions.iter().any(|&definition| {
            let bound_at = self.definition_value(definition).map_or_else(
                || {
                    definition
                        .focus_range(self.provider.db(), self.parsed)
                        .range()
                        .start()
                },
                Ranged::end,
            );
            runs_between(bound_at)
        })
    }

    /// Whether an assignment may bind an object that another expression still refers to, such as
    /// `b = a`, `b = frames[0]` or `b, c = pair`. Calls count as returning a new object.
    pub(crate) fn binds_shared_object(&self, definition: Definition<'db>) -> bool {
        match definition.kind(self.provider.db()) {
            DefinitionKind::Assignment(_) | DefinitionKind::AnnotatedAssignment(_) => !self
                .definition_value(definition)
                .is_some_and(ast::Expr::is_call_expr),
            DefinitionKind::NamedExpression(_) => true,
            _ => false,
        }
    }

    /// Whether `ty` infers that `expr` is one particular function or class.
    pub(crate) fn is_known_callable(&self, expr: &ast::Expr) -> bool {
        matches!(
            self.provider.inferred_type(expr),
            Some(Type::FunctionLiteral(_) | Type::ClassLiteral(_))
        )
    }

    /// Recover constructor or training options only while the variable still
    /// holds the original state. A later loop iteration can observe a write
    /// below the prediction, but a write to an unrelated binding cannot.
    pub(crate) fn unchanged_estimator_call(
        &self,
        expr: &'ast ast::Expr,
    ) -> Option<&'ast ast::ExprCall> {
        self.unchanged_call(expr, expr.range(), |_| true)
    }

    /// Check only the writes that invalidate this fact, through its point of use.
    pub(crate) fn unchanged_call(
        &self,
        expr: &'ast ast::Expr,
        at: TextRange,
        invalidates: impl Fn(Option<&str>) -> bool,
    ) -> Option<&'ast ast::ExprCall> {
        let origin = super::provenance::unique_reaching_call(self, expr)?;
        if let ast::Expr::Name(name) = expr
            && let Some(writes) = self.call_index().direct_writes.get(name.id.as_str())
        {
            let runs_between = self.runs_between(origin.range(), at);
            for write in writes {
                if !invalidates(write.method) || !runs_between(write.receiver.start()) {
                    continue;
                }
                let (defs, complete, _) = self.provider.raw_reaching_definitions(write.receiver)?;
                if !complete
                    || defs.into_iter().any(|def| {
                        self.definition_value(def)
                            .is_some_and(|value| value.range() == origin.range())
                    })
                {
                    return None;
                }
            }
        }
        Some(origin)
    }

    /// Evidence for a single concrete library instance, excluding shadowing
    /// packages and incomplete unions. The predicate matches the defining class.
    pub(crate) fn instance_evidence(
        &self,
        expr: &ast::Expr,
        root: &str,
        matches: impl FnOnce(&str, &str) -> bool,
    ) -> Option<crate::diagnostic::Evidence> {
        use crate::diagnostic::{Evidence, Fact};
        use crate::types::TypeEvidence;
        let (classes, uncertainty) = self.provider.nominal_fqns(expr);
        let [class] = classes.as_slice() else {
            return None;
        };
        if uncertainty != TypeUncertainty::None
            || class.module.split('.').next() != Some(root)
            || !matches(&class.module, &class.name)
            || self.provider.is_shadowed(root)
        {
            return None;
        }
        let evidence = TypeEvidence::matched_with(classes, self.provider.display_type(expr), None);
        Some(Evidence::new(expr.range(), Fact::Type(evidence)))
    }

    /// Whether `ty` infers a plain Python value such as a number, string or date.
    pub(crate) fn is_scalar(&self, expr: &ast::Expr) -> bool {
        let (classes, uncertainty) = self.provider.nominal_fqns(expr);
        uncertainty == TypeUncertainty::None
            && !classes.is_empty()
            && classes.iter().all(|class| {
                matches!(
                    (class.module.as_str(), class.name.as_str()),
                    ("builtins", "int" | "float" | "str" | "bool")
                        | ("datetime", "date" | "datetime" | "timedelta")
                )
            })
    }

    /// Whether another reference to the object may exist before `at`.
    pub(crate) fn is_aliased_before(
        &self,
        name: &'ast ast::ExprName,
        library: ObjectLibrary,
        at: TextRange,
    ) -> bool {
        self.disturbances(name, library).iter().any(|event| {
            event.kind == DisturbanceKind::Aliased && (event.deferred || event.at < at.end())
        })
    }

    /// Whether the shape or dtype of the object may change in place anywhere in its scope.
    pub(crate) fn may_be_reshaped(&self, name: &'ast ast::ExprName) -> bool {
        self.disturbances(name, ObjectLibrary::Numpy)
            .iter()
            .any(|event| event.kind == DisturbanceKind::Reshaped)
    }

    fn disturbances(&self, name: &'ast ast::ExprName, library: ObjectLibrary) -> Rc<[Disturbance]> {
        let function = self.enclosing_function(name.range());
        let scope = function.map_or_else(|| self.parsed.syntax().range(), Ranged::range);
        let key = (scope, name.id.as_str(), library);
        if let Some(cached) = self.disturbances.borrow().get(&key) {
            return Rc::clone(cached);
        }
        let mut finder = DisturbanceFinder {
            facts: self,
            name: name.id.as_str(),
            library,
            context: None,
            deferred: false,
            events: Vec::new(),
        };
        let body = function.map_or(&self.parsed.syntax().body, |function| &function.body);
        finder.visit_body(body);
        let events: Rc<[Disturbance]> = finder.events.into();
        self.disturbances
            .borrow_mut()
            .insert(key, Rc::clone(&events));
        events
    }

    /// Whether `ty` proves that `expr` is an object of another library, such as a local class with
    /// the method names of a frame. Unknown types are not foreign, unless a first-party module
    /// replaces the library itself.
    pub(crate) fn is_foreign_frame(&self, expr: &ast::Expr, library: ObjectLibrary) -> bool {
        let (root, probes): (&str, &[ProbeId]) = match library {
            ObjectLibrary::Pandas => ("pandas", &[ProbeId::PandasDataFrame]),
            ObjectLibrary::Polars => (
                "polars",
                &[ProbeId::PolarsDataFrame, ProbeId::PolarsLazyFrame],
            ),
            ObjectLibrary::Numpy => return false,
        };
        if self.provider.is_shadowed(root) {
            return true;
        }
        let (fqns, uncertainty) = self.provider.nominal_fqns(expr);
        let is_library_class =
            |module: &str| module == root || module.split('.').next() == Some(root);
        uncertainty == TypeUncertainty::None
            && fqns.iter().any(|fqn| !is_library_class(&fqn.module))
            && !probes
                .iter()
                .any(|&probe| self.provider.matches_probe(expr, probe).matched)
    }

    /// Direct `NumPy` assignments invalidate the API assumed by broadcast fixes.
    /// Use ty's indexed definitions; reflective changes at runtime are out of scope.
    pub(crate) fn has_numpy_member_assignment(&self) -> bool {
        *self.has_numpy_member_assignment.get_or_init(|| {
            let db = self.provider.db();
            let index = ty_python_core::semantic_index(db, self.provider.program_file());
            index.scope_ids().any(|scope| {
                index
                    .use_def_map(db, scope.file_scope_id(db))
                    .definitions_with_usage()
                    .any(|(_, def, _)| {
                        let target = match def.kind(db) {
                            DefinitionKind::Assignment(a) => a.target(self.parsed),
                            DefinitionKind::AnnotatedAssignment(a) if a.has_value() => {
                                a.target(self.parsed)
                            }
                            _ => return false,
                        };
                        target.is_attribute_expr()
                            && self.provider.library_member(target, "numpy").is_some()
                    })
            })
        })
    }

    /// A write through an alias can change either side of a Polars migration.
    pub(crate) fn has_polars_api_write(&self) -> bool {
        *self.has_polars_api_write.get_or_init(|| {
            ast::helpers::any_over_body(&self.parsed.syntax().body, |expr| {
                matches!(expr, ast::Expr::Attribute(attr) if attr.ctx != ast::ExprContext::Load
                    && matches!(attr.attr.as_str(), "Utf8" | "String" | "concat" | "union" | "Categorical"))
            })
        })
    }

    /// Whether `name` can only be the builtin of that name.
    pub(crate) fn is_builtin(&self, name: &ast::ExprName) -> bool {
        self.provider
            .model()
            .reaching_definitions(name)
            .is_some_and(|defs| defs.definitions().is_empty())
    }
}

/// Builtins that only read their arguments.
const READING_BUILTINS: &[&str] = &[
    "bool",
    "id",
    "isinstance",
    "len",
    "print",
    "repr",
    "str",
    "type",
];

/// pandas methods that return a new object and leave the frame unchanged without `inplace=True`.
const PANDAS_READING_METHODS: &[&str] = &[
    "agg",
    "aggregate",
    "all",
    "any",
    "assign",
    "astype",
    "copy",
    "corr",
    "count",
    "describe",
    "drop",
    "drop_duplicates",
    "dropna",
    "duplicated",
    "equals",
    "explode",
    "fillna",
    "filter",
    "groupby",
    "head",
    "info",
    "isin",
    "isna",
    "isnull",
    "items",
    "iterrows",
    "itertuples",
    "join",
    "max",
    "mean",
    "median",
    "melt",
    "memory_usage",
    "merge",
    "min",
    "nlargest",
    "notna",
    "notnull",
    "nsmallest",
    "nunique",
    "pivot",
    "pivot_table",
    "query",
    "rename",
    "replace",
    "reset_index",
    "round",
    "sample",
    "select_dtypes",
    "set_index",
    "sort_index",
    "sort_values",
    "std",
    "sum",
    "tail",
    "to_csv",
    "to_dict",
    "to_excel",
    "to_json",
    "to_parquet",
    "to_string",
    "value_counts",
    "var",
];

/// Polars methods that return a new object and leave the frame unchanged.
const POLARS_READING_METHODS: &[&str] = &[
    "bottom_k",
    "cast",
    "clone",
    "collect",
    "collect_schema",
    "count",
    "describe",
    "drop",
    "drop_nulls",
    "equals",
    "explain",
    "explode",
    "fill_null",
    "filter",
    "gather_every",
    "get_column",
    "glimpse",
    "group_by",
    "head",
    "is_duplicated",
    "is_empty",
    "is_unique",
    "iter_rows",
    "join",
    "join_asof",
    "lazy",
    "limit",
    "max",
    "mean",
    "min",
    "n_unique",
    "null_count",
    "pivot",
    "rename",
    "reverse",
    "rows",
    "sample",
    "select",
    "slice",
    "sort",
    "sum",
    "tail",
    "to_dicts",
    "to_pandas",
    "top_k",
    "unique",
    "unpivot",
    "with_columns",
    "with_row_index",
    "write_csv",
    "write_json",
    "write_parquet",
];

/// `ndarray` methods that return a new array or a scalar.
const NUMPY_READING_METHODS: &[&str] = &[
    "all", "any", "argmax", "argmin", "argsort", "astype", "copy", "cumsum", "dot", "item", "max",
    "mean", "min", "nonzero", "prod", "round", "std", "sum", "tolist", "trace", "var",
];

/// `NumPy` functions that only read their inputs and never return a writable view of them.
const NUMPY_READING_FUNCTIONS: &[&str] = &[
    "abs",
    "absolute",
    "all",
    "allclose",
    "any",
    "argsort",
    "array",
    "array_equal",
    "concatenate",
    "cov",
    "cumsum",
    "dot",
    "exp",
    "full_like",
    "hstack",
    "isfinite",
    "isnan",
    "linalg.cond",
    "linalg.det",
    "linalg.eig",
    "linalg.eigh",
    "linalg.inv",
    "linalg.norm",
    "linalg.solve",
    "log",
    "matmul",
    "max",
    "mean",
    "median",
    "min",
    "ones_like",
    "outer",
    "prod",
    "sort",
    "sqrt",
    "square",
    "stack",
    "std",
    "sum",
    "trace",
    "vdot",
    "vstack",
    "where",
    "zeros_like",
];

/// Functions in the list above that take one array. Their second positional argument is `out`.
const NUMPY_UNARY_UFUNCS: &[&str] = &[
    "abs", "absolute", "exp", "isfinite", "isnan", "log", "sqrt", "square",
];

/// Frame attributes that expose the frame itself or its buffers. All others read a column or
/// metadata, which is a copy under the copy-on-write rules of pandas 3 and Polars.
const FRAME_VIEWS: &[&str] = &["T", "at", "flags", "iat", "iloc", "loc", "array", "values"];

/// Method names that write into a frame. A bound method taken from here can be called later.
const FRAME_WRITERS: &[&str] = &[
    "extend",
    "insert",
    "insert_column",
    "drop_in_place",
    "pop",
    "replace_column",
    "update",
];

const NUMPY_VIEWS: &[&str] = &["T", "base", "data", "flat", "imag", "mT", "real"];
const NUMPY_METADATA: &[&str] = &["dtype", "itemsize", "nbytes", "ndim", "shape", "size"];

impl ObjectLibrary {
    pub(crate) fn root(self) -> &'static str {
        match self {
            Self::Pandas => "pandas",
            Self::Polars => "polars",
            Self::Numpy => "numpy",
        }
    }

    fn is_view(self, attr: &str) -> bool {
        match self {
            Self::Pandas | Self::Polars => FRAME_VIEWS.contains(&attr),
            Self::Numpy => NUMPY_VIEWS.contains(&attr),
        }
    }

    /// Whether reading an attribute, without calling it, gives no way to change the object later.
    /// A saved bound method does: `fill = df.fillna` allows `fill(0, inplace=True)`.
    fn reads_attribute(self, attr: &str) -> bool {
        match self {
            Self::Pandas | Self::Polars => {
                let methods = if self == Self::Pandas {
                    PANDAS_READING_METHODS
                } else {
                    POLARS_READING_METHODS
                };
                !FRAME_WRITERS.contains(&attr) && !methods.contains(&attr) && !attr.starts_with('_')
            }
            Self::Numpy => NUMPY_METADATA.contains(&attr),
        }
    }

    fn method_effect(self, method: &str, arguments: &ast::Arguments) -> Option<DisturbanceKind> {
        let reads = match self {
            Self::Pandas => PANDAS_READING_METHODS,
            Self::Polars => POLARS_READING_METHODS,
            Self::Numpy => NUMPY_READING_METHODS,
        };
        // `inplace=`, `astype(copy=False)`, `out=` and unknown `**kwargs` can break the promise.
        let is_plain = arguments.keywords.iter().all(|keyword| {
            keyword
                .arg
                .as_ref()
                .is_some_and(|arg| !matches!(arg.as_str(), "inplace" | "in_place" | "copy" | "out"))
        });
        // The fifth positional parameter of `ndarray.astype` is `copy`.
        let is_plain = is_plain
            && arguments.args.len() <= 4
            && !arguments.args.iter().any(ast::Expr::is_starred_expr);
        if reads.contains(&method) && is_plain {
            (self == Self::Numpy && method == "copy").then_some(DisturbanceKind::SequenceAlias)
        } else if self == Self::Numpy && method == "resize" {
            Some(DisturbanceKind::Reshaped)
        } else {
            Some(DisturbanceKind::Mutated)
        }
    }
}

/// Returns how many leading positional arguments the `NumPy` function `member` only reads.
fn count_numpy_read_arguments(member: &str, arguments: &ast::Arguments) -> usize {
    // `np.array(a, copy=False)` returns `a` itself, and a spread can hide it or `out`.
    if !NUMPY_READING_FUNCTIONS.contains(&member)
        || has_star_or_kw_spread(arguments)
        || arguments.find_keyword("copy").is_some()
    {
        0
    } else if NUMPY_UNARY_UFUNCS.contains(&member) {
        1
    } else if member == "where" {
        3
    } else {
        2
    }
}

/// Collects the uses of one name that may disturb the object it holds.
struct DisturbanceFinder<'f, 'a, 'db, 'ast> {
    facts: &'f FileFacts<'a, 'db, 'ast>,
    name: &'ast str,
    library: ObjectLibrary,
    /// What happens to the object when the next visited expression evaluates to it. `None` means
    /// that it is only read. Every visit resets this to `Aliased`, the safe default.
    context: Option<DisturbanceKind>,
    deferred: bool,
    events: Vec<Disturbance>,
}

impl<'ast> DisturbanceFinder<'_, '_, '_, 'ast> {
    fn visit_in(&mut self, expr: &'ast ast::Expr, context: Option<DisturbanceKind>) {
        self.context = context;
        self.visit_expr(expr);
    }

    fn record(&mut self, kind: DisturbanceKind, at: TextSize) {
        self.events.push(Disturbance {
            kind,
            at,
            deferred: self.deferred,
        });
    }

    /// Whether `expr` evaluates to the tracked object or to a view that shares its data.
    fn is_tracked(&self, expr: &ast::Expr) -> bool {
        match expr {
            ast::Expr::Name(name) => name.id.as_str() == self.name,
            ast::Expr::Attribute(attr) => {
                self.library.is_view(attr.attr.as_str()) && self.is_tracked(&attr.value)
            }
            ast::Expr::Subscript(subscript) => {
                self.library == ObjectLibrary::Numpy && self.is_tracked(&subscript.value)
            }
            _ => false,
        }
    }

    /// Whether `expr` is the array behind one column of a tracked pandas frame, or a view of it.
    /// It is often writable: `.array` always is, and `.values` and `.to_numpy()` are for string
    /// columns.
    fn is_column_array(&self, expr: &ast::Expr) -> bool {
        let column = match expr {
            ast::Expr::Attribute(attr) if matches!(attr.attr.as_str(), "array" | "values") => {
                &attr.value
            }
            ast::Expr::Attribute(attr) if NUMPY_VIEWS.contains(&attr.attr.as_str()) => {
                return self.is_column_array(&attr.value);
            }
            ast::Expr::Subscript(subscript) => {
                // One element or a filtered copy is not a view.
                let slice = subscript.slice.as_ref();
                return !slice.is_compare_expr()
                    && self.is_column_array(&subscript.value)
                    && !self.facts.is_scalar(slice);
            }
            ast::Expr::Call(call) => match call.func.as_ref() {
                ast::Expr::Attribute(attr) if attr.attr.as_str() == "to_numpy" => &attr.value,
                _ => return false,
            },
            _ => return false,
        };
        self.library == ObjectLibrary::Pandas
            && match column.as_ref() {
                // A list of columns selects a new frame.
                ast::Expr::Subscript(subscript) => {
                    !subscript.slice.is_list_expr() && self.is_tracked(&subscript.value)
                }
                ast::Expr::Attribute(attr) => {
                    !matches!(attr.attr.as_str(), "columns" | "index")
                        && self.is_tracked(&attr.value)
                }
                _ => false,
            }
    }

    /// A view can hide a binding in any index, as in `a[0 if (box := [a]) else 1].T`.
    fn visit_indices(&mut self, mut expr: &'ast ast::Expr) -> &'ast ast::Expr {
        loop {
            expr = match expr {
                ast::Expr::Attribute(attr) => &attr.value,
                ast::Expr::Subscript(subscript) => {
                    self.visit_in(&subscript.slice, None);
                    &subscript.value
                }
                _ => return expr,
            };
        }
    }

    /// Visits an assignment or deletion target. Writing through the tracked name disturbs it, and
    /// rebinding the bare name does not, because `ty` reports that as a new definition. `at` is the
    /// moment of the write, which for an assignment comes after its value is evaluated.
    fn visit_target(&mut self, target: &'ast ast::Expr, at: TextSize) {
        match target {
            ast::Expr::Name(_) => {}
            ast::Expr::Tuple(ast::ExprTuple { elts, .. })
            | ast::Expr::List(ast::ExprList { elts, .. }) => {
                for element in elts {
                    self.visit_target(element, at);
                }
            }
            ast::Expr::Starred(starred) => self.visit_target(&starred.value, at),
            _ => {
                let base = self.visit_indices(target);
                if matches!(base, ast::Expr::Name(name) if name.id.as_str() == self.name) {
                    let kind = if self.library == ObjectLibrary::Numpy && target.is_attribute_expr()
                    {
                        DisturbanceKind::Reshaped
                    } else {
                        DisturbanceKind::Mutated
                    };
                    self.record(kind, at);
                } else {
                    // `df["k"].to_numpy()[0] = 1` writes into `df`.
                    let is_shared = self.is_column_array(base);
                    self.visit_in(base, is_shared.then_some(DisturbanceKind::Mutated));
                }
            }
        }
    }

    fn visit_deferred(&mut self, visit: impl FnOnce(&mut Self)) {
        let outer = std::mem::replace(&mut self.deferred, true);
        visit(self);
        self.deferred = outer;
    }

    fn visit_binary_operands(
        &mut self,
        left: &'ast ast::Expr,
        right: &'ast ast::Expr,
        read_effect: Option<DisturbanceKind>,
    ) {
        for (operand, other) in [(left, right), (right, left)] {
            // An unknown operator (including the reflected one) can mutate its input.
            let effect = if self.library != ObjectLibrary::Numpy || !self.is_tracked(operand) {
                None
            } else if self.known_numeric_operand(other) {
                read_effect
            } else {
                Some(DisturbanceKind::Mutated)
            };
            self.visit_in(operand, effect);
        }
    }

    fn known_numeric_operand(&self, expr: &ast::Expr) -> bool {
        if expr.is_number_literal_expr() || expr.is_boolean_literal_expr() {
            return true;
        }
        let (classes, uncertainty) = self.facts.provider.nominal_fqns(expr);
        uncertainty == TypeUncertainty::None
            && !classes.is_empty()
            && classes.iter().all(|class| {
                matches!(
                    (class.module.as_str(), class.name.as_str()),
                    ("builtins", "int" | "float" | "complex" | "bool") | ("numpy", "ndarray")
                )
            })
    }

    fn visit_call(&mut self, call: &'ast ast::ExprCall) {
        if self.library == ObjectLibrary::Numpy
            && let [arg] = &*call.arguments.args
            && call.arguments.keywords.is_empty()
            && self.is_tracked(arg)
            && self
                .facts
                .provider
                .library_member(&call.func, "numpy")
                .as_deref()
                == Some("diag")
        {
            // A bare vector produces a copy. Slicing can change the rank, so
            // conservatively invalidate the base after the call returns.
            let effect = if arg.is_name_expr() {
                DisturbanceKind::DiagonalView
            } else {
                DisturbanceKind::Aliased
            };
            self.visit_in(arg, None);
            self.record(effect, call.end());
            return;
        }
        let inputs = self.count_read_arguments(call);
        let context_of = |is_input: bool| (!is_input).then_some(DisturbanceKind::Mutated);
        match call.func.as_ref() {
            ast::Expr::Attribute(attr) if self.is_tracked(&attr.value) => {
                let effect = self
                    .library
                    .method_effect(attr.attr.as_str(), &call.arguments);
                self.visit_in(&attr.value, effect);
            }
            // `df["k"].replace(..., inplace=True)` and `df["k"].update(...)` write into `df`
            // before pandas 3.
            ast::Expr::Attribute(attr)
                if self.library == ObjectLibrary::Pandas
                    && (attr.attr.as_str() == "update"
                        || call.arguments.find_keyword("inplace").is_some()) =>
            {
                self.visit_target(&attr.value, call.start());
            }
            ast::Expr::Attribute(attr) if self.is_column_array(&attr.value) => {
                let method = attr.attr.as_str();
                let effect = ObjectLibrary::Numpy.method_effect(method, &call.arguments);
                self.visit_in(&attr.value, effect);
            }
            ast::Expr::Attribute(attr) => self.visit_in(&attr.value, None),
            callee => self.visit_expr(callee),
        }
        for (index, argument) in call.arguments.args.iter().enumerate() {
            self.visit_in(argument, context_of(index < inputs));
        }
        for keyword in &call.arguments.keywords {
            let writes = keyword.arg.as_ref().is_some_and(|arg| arg == "out");
            self.visit_in(&keyword.value, context_of(inputs > 0 && !writes));
        }
    }

    /// Returns how many leading positional arguments a call only reads. Zero means that it may
    /// change or keep any argument.
    fn count_read_arguments(&self, call: &ast::ExprCall) -> usize {
        let all_or_none = |reads: bool| if reads { usize::MAX } else { 0 };
        if let ast::Expr::Name(name) = call.func.as_ref() {
            // A direct import (possibly aliased) reads its inputs just like pd.merge.
            if self.library == ObjectLibrary::Pandas
                && let Some(defs) = self.facts.provider.model().reaching_definitions(name)
                && defs.identifies_all_bindings()
                && let [def] = defs.definitions()
                && let DefinitionKind::ImportFrom(import) = def.kind(self.facts.provider.db())
                && import.alias(self.facts.parsed).name.as_str() == "merge"
                && import.import(self.facts.parsed).level == 0
                && import.import(self.facts.parsed).module.as_deref() == Some("pandas")
                && !self.facts.pandas_shadowed()
            {
                return usize::MAX;
            }
            return all_or_none(
                READING_BUILTINS.contains(&name.id.as_str()) && self.facts.is_builtin(name),
            );
        }
        let ast::Expr::Attribute(attr) = call.func.as_ref() else {
            return 0;
        };
        let provider = self.facts.provider;
        if let Some(member) = provider.library_member(&call.func, ObjectLibrary::Numpy.root()) {
            return count_numpy_read_arguments(&member, &call.arguments);
        }
        if self.library == ObjectLibrary::Numpy {
            return 0;
        }
        match provider.library_member(&call.func, self.library.root()) {
            // Top-level pandas and Polars functions return new objects.
            Some(member) => all_or_none(!member.contains('.')),
            None => all_or_none(
                matches!(attr.attr.as_str(), "merge" | "join" | "equals")
                    && !self.facts.is_foreign_frame(&attr.value, self.library),
            ),
        }
    }
}

impl<'ast> Visitor<'ast> for DisturbanceFinder<'_, '_, '_, 'ast> {
    fn visit_stmt(&mut self, stmt: &'ast ast::Stmt) {
        self.context = Some(DisturbanceKind::Aliased);
        match stmt {
            ast::Stmt::FunctionDef(function) => {
                for decorator in &function.decorator_list {
                    self.visit_decorator(decorator);
                }
                for default in function
                    .parameters
                    .iter()
                    .filter_map(ast::AnyParameterRef::default)
                {
                    self.visit_expr(default);
                }
                if !function.parameters.includes(self.name) {
                    self.visit_deferred(|finder| finder.visit_body(&function.body));
                }
            }
            ast::Stmt::ClassDef(_) => self.visit_deferred(|finder| walk_stmt(finder, stmt)),
            ast::Stmt::Global(ast::StmtGlobal { names, .. })
            | ast::Stmt::Nonlocal(ast::StmtNonlocal { names, .. }) => {
                if names.iter().any(|name| name.as_str() == self.name) {
                    self.record(DisturbanceKind::Reshaped, stmt.start());
                }
            }
            ast::Stmt::Assign(assign) => {
                self.visit_expr(&assign.value);
                let binds_name = assign.targets.iter().any(|target| {
                    matches!(target, ast::Expr::Name(name) if name.id.as_str() == self.name)
                });
                if binds_name && assign.targets.len() > 1 {
                    // `a = b = value` gives the object a second name.
                    self.record(DisturbanceKind::Aliased, assign.value.end());
                }
                for target in &assign.targets {
                    self.visit_target(target, assign.value.end());
                }
            }
            ast::Stmt::AnnAssign(assign) => {
                if let Some(value) = assign.value.as_deref() {
                    self.visit_expr(value);
                    self.visit_target(&assign.target, value.end());
                }
            }
            ast::Stmt::AugAssign(assign) => {
                self.visit_expr(&assign.value);
                self.visit_target(&assign.target, assign.value.end());
            }
            ast::Stmt::Delete(delete) => {
                for target in &delete.targets {
                    self.visit_target(target, target.start());
                }
            }
            ast::Stmt::Expr(statement) => match statement.value.as_ref() {
                // A discarded sequence cannot retain its elements for a later write.
                ast::Expr::List(ast::ExprList { elts, .. })
                | ast::Expr::Tuple(ast::ExprTuple { elts, .. }) => {
                    for element in elts {
                        self.visit_in(element, None);
                    }
                }
                expr => self.visit_in(expr, None),
            },
            ast::Stmt::Return(ast::StmtReturn {
                value: Some(value), ..
            }) => {
                // A nested function hands the object to its caller.
                let context = self.deferred.then_some(DisturbanceKind::Aliased);
                self.visit_in(value, context);
            }
            _ => walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &'ast ast::Expr) {
        let context = self.context.replace(DisturbanceKind::Aliased);
        let is_store = match expr {
            ast::Expr::Attribute(attr) => !attr.ctx.is_load(),
            ast::Expr::Subscript(subscript) => !subscript.ctx.is_load(),
            _ => false,
        };
        if is_store {
            // The target of a `for`, `with` or comprehension.
            self.visit_target(expr, expr.end());
            return;
        }
        if self.is_tracked(expr) || self.is_column_array(expr) {
            if let Some(kind) = context {
                self.record(kind, expr.start());
            }
            self.visit_indices(expr);
            return;
        }
        match expr {
            ast::Expr::Call(call) => self.visit_call(call),
            ast::Expr::Attribute(attr) => {
                let reads = !self.is_tracked(&attr.value)
                    || self.library.reads_attribute(attr.attr.as_str());
                self.visit_in(
                    &attr.value,
                    if reads {
                        None
                    } else {
                        Some(DisturbanceKind::Aliased)
                    },
                );
            }
            ast::Expr::Subscript(subscript) => {
                // `(df, other)[0]` is `df` itself.
                let is_read =
                    self.is_tracked(&subscript.value) || self.is_column_array(&subscript.value);
                let context = (!is_read).then_some(DisturbanceKind::Aliased);
                self.visit_in(&subscript.value, context);
                self.visit_in(&subscript.slice, None);
            }
            ast::Expr::If(branch) => {
                // The condition runs before the true branch despite appearing after it.
                let start = self.events.len();
                self.visit_expr(&branch.test);
                for event in &mut self.events[start..] {
                    event.at = branch.start();
                }
                self.visit_expr(&branch.body);
                self.visit_expr(&branch.orelse);
            }
            ast::Expr::BinOp(binary) => {
                // Sequence concatenation and repetition share nested rows.
                let effect = matches!(binary.op, ast::Operator::Add | ast::Operator::Mult)
                    .then_some(DisturbanceKind::SequenceAlias);
                self.visit_binary_operands(&binary.left, &binary.right, effect);
            }
            ast::Expr::UnaryOp(unary) => self.visit_in(&unary.operand, None),
            ast::Expr::Compare(compare) => match (&*compare.ops, &*compare.operands) {
                ([ast::CmpOp::Is | ast::CmpOp::IsNot], [left, right]) => {
                    self.visit_in(left, None);
                    self.visit_in(right, None);
                }
                ([_], [left, right]) => self.visit_binary_operands(left, right, None),
                // Both neighbours of a chained comparison can overload their operator.
                _ => walk_expr(self, expr),
            },
            ast::Expr::Lambda(lambda) => {
                // Defaults run here, outside the scope of the parameters.
                let parameters = lambda.parameters.as_deref();
                for default in parameters
                    .into_iter()
                    .flat_map(ast::Parameters::iter)
                    .filter_map(ast::AnyParameterRef::default)
                {
                    self.visit_in(default, Some(DisturbanceKind::Aliased));
                }
                if !parameters.is_some_and(|parameters| parameters.includes(self.name)) {
                    self.visit_deferred(|finder| {
                        finder.visit_in(&lambda.body, Some(DisturbanceKind::Aliased));
                    });
                }
            }
            // Containers retain their elements even in read-only operands like `[a] * 2`.
            // Walk their children with the default Aliased context.
            _ => walk_expr(self, expr),
        }
    }
}
