use std::cell::{OnceCell, RefCell};

use ruff_db::files::File;
use ruff_db::parsed::{ParsedModuleRef, parsed_module};
use ruff_python_ast as ast;
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;
use ty_module_resolver::{ModuleName, file_to_module, resolve_module_confident};
use ty_python_core::ProgramFile;
use ty_python_core::definition::{Definition, DefinitionKind};
use ty_python_semantic::types::{ProgramEnvironment, Type, TypeDefinition, TypeDetail};
use ty_python_semantic::{Db as SemanticDb, HasType, SemanticModel};

use crate::diagnostic::{Evidence, EvidenceOrigin, Fact};
use crate::types::db::XpxDb;

/// Preserve unbound paths but not constraints on whether the module itself
/// finishes importing (e.g. a call can raise before reaching the end).
pub(crate) fn runtime_bindings<'db>(
    db: &'db dyn SemanticDb,
    file: File,
    name: &str,
    parsed: &ParsedModuleRef,
) -> impl Iterator<Item = Option<Definition<'db>>> {
    let source = db.program_file(file);
    let scope = ty_python_core::global_scope(db, source);
    let symbol = ty_python_core::place_table(db, scope).symbol_id(name);
    let index = ty_python_core::semantic_index(db, source);
    symbol
        .into_iter()
        .flat_map(move |symbol| {
            ty_python_core::use_def_map(db, scope).end_of_scope_symbol_bindings(symbol)
        })
        .map(|row| row.binding.definition())
        .filter(move |binding| {
            binding.is_none_or(|def| {
                let kind = def.kind(db);
                kind.is_user_visible()
                    && !index
                        .is_in_type_checking_block(def.file_scope(db), kind.target_range(parsed))
            })
        })
}

/// Capture coordinates before the database snapshot or source changes.
pub(crate) fn evidence_origin(db: &XpxDb, file: File, range: TextRange) -> Option<EvidenceOrigin> {
    let source = ruff_db::source::source_text(db, file);
    let index = ruff_db::source::line_index(db, file);
    Some(EvidenceOrigin {
        path: file.path(db).as_system_path()?.as_std_path().to_path_buf(),
        location: Some(index.line_column(range.start(), source.as_str())),
        end_location: Some(index.line_column(range.end(), source.as_str())),
        cell: None,
        cell_id: None,
    })
}

const MAX_TYPE_UNWRAP_DEPTH: usize = 8;
const MAX_PROBE_TYPE_VISITS: usize = 128;
const MAX_PROBE_RECURSION_DEPTH: usize = 32;

/// Canonical nominal class fully-qualified name (`module`, `name`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct NominalClassFqn {
    pub module: String,
    pub name: String,
}

impl NominalClassFqn {
    pub fn matches(&self, module: &str, name: &str) -> bool {
        self.module == module && self.name == name
    }
}

/// Structured uncertainty carried through [`TypeProvider`] for diagnostics and safe-fix gating.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TypeUncertainty {
    /// Type was proven conclusively without dynamic/unknown ambiguity.
    None,
    /// Expression inferred as `Any` or `Unknown` (or inherited from an unresolved base).
    Dynamic,
    /// Expression could not be inferred (`None`, `Divergent`, or `Never`).
    Unresolved,
    /// Union where some members match and others are dynamic/unresolved.
    PartialUnion,
    /// Union where some members match and other concrete members do not match.
    MixedUnion,
    /// Probe type could not be resolved in the current environment.
    MissingProbe,
    /// Expression is a class object (`ClassLiteral` / `type[...]`), not an instance.
    ClassObjectNotInstance,
}

/// Structured provenance evidence returned by [`TypeProvider`] queries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeEvidence {
    pub matched: bool,
    pub uncertainty: TypeUncertainty,
    pub matched_fqns: Vec<NominalClassFqn>,
    pub display_summary: Option<String>,
    pub note: Option<String>,
}

impl TypeEvidence {
    pub fn matched_with(
        matched_fqns: Vec<NominalClassFqn>,
        display_summary: Option<String>,
        note: Option<String>,
    ) -> Self {
        Self {
            matched: true,
            uncertainty: TypeUncertainty::None,
            matched_fqns,
            display_summary,
            note,
        }
    }

    pub fn unmatched(
        uncertainty: TypeUncertainty,
        matched_fqns: Vec<NominalClassFqn>,
        display_summary: Option<String>,
        note: Option<String>,
    ) -> Self {
        Self {
            matched: false,
            uncertainty,
            matched_fqns,
            display_summary,
            note,
        }
    }
}

/// Well-known nominal instance and dtype specialization probes defined in `_xpx_probes.pyi`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProbeId {
    Sentinel,
    PolarsLazyFrame,
    PolarsDataFrame,
    PolarsExpr,
    PolarsFrame,
    PolarsElement,
    PolarsArray,
    PolarsEnum,
    NumpyNdarrayFloat64,
    NumpyNdarrayFloat32,
    NumpyNdarrayFloat16,
    NumpyNdarrayInt64,
    NumpyNdarrayInt32,
    NumpyNdarrayBool,
    NumpyNdarray1d,
    NumpyNdarray2d,
    NumpyFloat64,
    NumpyFloat32,
    NumpyFloat16,
    NumpyInt64,
    NumpyInt32,
    NumpyBool,
    PandasDataFrame,
    PandasSeries,
    PlotlyFigure,
    PlotlyFigureWidget,
    StatsmodelsOls,
    StatsmodelsRegressionResults,
    SkfolioMeanRisk,
    CvxpyExpression,
    CvxpyVariable,
    LightgbmDataset,
    LightgbmBooster,
    LightgbmClassifier,
    LightgbmRegressor,
    XgboostDMatrix,
    XgboostBooster,
    XgboostRegressor,
    CoreforecastGroupedArray,
    MlforecastMLForecast,
    StatsforecastStatsForecast,
    HierarchicalforecastReconciliation,
}

impl ProbeId {
    const fn probe_fn_name(self) -> &'static str {
        match self {
            Self::Sentinel => "_probe_sentinel",
            Self::PolarsLazyFrame => "_probe_pl_lazyframe",
            Self::PolarsDataFrame => "_probe_pl_dataframe",
            Self::PolarsExpr => "_probe_pl_expr",
            Self::PolarsFrame => "_probe_pl_frame",
            Self::PolarsElement => "_probe_pl_element",
            Self::PolarsArray => "_probe_pl_array",
            Self::PolarsEnum => "_probe_pl_enum",
            Self::NumpyNdarrayFloat64 => "_probe_np_ndarray_float64",
            Self::NumpyNdarrayFloat32 => "_probe_np_ndarray_float32",
            Self::NumpyNdarrayFloat16 => "_probe_np_ndarray_float16",
            Self::NumpyNdarrayInt64 => "_probe_np_ndarray_int64",
            Self::NumpyNdarrayInt32 => "_probe_np_ndarray_int32",
            Self::NumpyNdarrayBool => "_probe_np_ndarray_bool",
            Self::NumpyNdarray1d => "_probe_np_ndarray_1d",
            Self::NumpyNdarray2d => "_probe_np_ndarray_2d",
            Self::NumpyFloat64 => "_probe_np_float64",
            Self::NumpyFloat32 => "_probe_np_float32",
            Self::NumpyFloat16 => "_probe_np_float16",
            Self::NumpyInt64 => "_probe_np_int64",
            Self::NumpyInt32 => "_probe_np_int32",
            Self::NumpyBool => "_probe_np_bool",
            Self::PandasDataFrame => "_probe_pd_dataframe",
            Self::PandasSeries => "_probe_pd_series",
            Self::PlotlyFigure => "_probe_plotly_figure",
            Self::PlotlyFigureWidget => "_probe_plotly_figure_widget",
            Self::StatsmodelsOls => "_probe_sm_ols",
            Self::StatsmodelsRegressionResults => "_probe_sm_regression_results",
            Self::SkfolioMeanRisk => "_probe_skf_mean_risk",
            Self::CvxpyExpression => "_probe_cp_expression",
            Self::CvxpyVariable => "_probe_cp_variable",
            Self::LightgbmDataset => "_probe_lgb_dataset",
            Self::LightgbmBooster => "_probe_lgb_booster",
            Self::LightgbmClassifier => "_probe_lgb_classifier",
            Self::LightgbmRegressor => "_probe_lgb_regressor",
            Self::XgboostDMatrix => "_probe_xgb_dmatrix",
            Self::XgboostBooster => "_probe_xgb_booster",
            Self::XgboostRegressor => "_probe_xgb_regressor",
            Self::CoreforecastGroupedArray => "_probe_cf_grouped_array",
            Self::MlforecastMLForecast => "_probe_mlf_mlforecast",
            Self::StatsforecastStatsForecast => "_probe_sf_statsforecast",
            Self::HierarchicalforecastReconciliation => "_probe_hf_reconciliation",
        }
    }

    const fn library_root(self) -> Option<&'static str> {
        match self {
            Self::Sentinel => None,
            Self::PolarsLazyFrame
            | Self::PolarsDataFrame
            | Self::PolarsExpr
            | Self::PolarsFrame
            | Self::PolarsElement
            | Self::PolarsArray
            | Self::PolarsEnum => Some("polars"),
            Self::NumpyNdarrayFloat64
            | Self::NumpyNdarrayFloat32
            | Self::NumpyNdarrayFloat16
            | Self::NumpyNdarrayInt64
            | Self::NumpyNdarrayInt32
            | Self::NumpyNdarrayBool
            | Self::NumpyNdarray1d
            | Self::NumpyNdarray2d
            | Self::NumpyFloat64
            | Self::NumpyFloat32
            | Self::NumpyFloat16
            | Self::NumpyInt64
            | Self::NumpyInt32
            | Self::NumpyBool => Some("numpy"),
            Self::PandasDataFrame | Self::PandasSeries => Some("pandas"),
            Self::PlotlyFigure | Self::PlotlyFigureWidget => Some("plotly"),
            Self::StatsmodelsOls | Self::StatsmodelsRegressionResults => Some("statsmodels"),
            Self::SkfolioMeanRisk => Some("skfolio"),
            Self::CvxpyExpression | Self::CvxpyVariable => Some("cvxpy"),
            Self::LightgbmDataset
            | Self::LightgbmBooster
            | Self::LightgbmClassifier
            | Self::LightgbmRegressor => Some("lightgbm"),
            Self::XgboostDMatrix | Self::XgboostBooster | Self::XgboostRegressor => Some("xgboost"),
            Self::CoreforecastGroupedArray => Some("coreforecast"),
            Self::MlforecastMLForecast => Some("mlforecast"),
            Self::StatsforecastStatsForecast => Some("statsforecast"),
            Self::HierarchicalforecastReconciliation => Some("hierarchicalforecast"),
        }
    }

    const fn is_ndarray_dtype_probe(self) -> bool {
        matches!(
            self,
            Self::NumpyNdarrayFloat64
                | Self::NumpyNdarrayFloat32
                | Self::NumpyNdarrayFloat16
                | Self::NumpyNdarrayInt64
                | Self::NumpyNdarrayInt32
                | Self::NumpyNdarrayBool
        )
    }

    /// Returns conflicting dtype probes (including same-family peers!) that a genuine specialized
    /// array or scalar MUST NOT match. Rejects `NDArray[Any]`, bare `np.ndarray`,
    /// `NDArray[np.floating]`, `NDArray[np.signedinteger[Any]]`, and `np.floating[Any]`.
    const fn conflicting_probes(self) -> &'static [Self] {
        match self {
            Self::NumpyNdarrayFloat64 => &[
                Self::NumpyNdarrayFloat32,
                Self::NumpyNdarrayFloat16,
                Self::NumpyNdarrayInt64,
                Self::NumpyNdarrayBool,
            ],
            Self::NumpyNdarrayFloat32 => &[
                Self::NumpyNdarrayFloat64,
                Self::NumpyNdarrayFloat16,
                Self::NumpyNdarrayInt64,
                Self::NumpyNdarrayBool,
            ],
            Self::NumpyNdarrayFloat16 => &[
                Self::NumpyNdarrayFloat64,
                Self::NumpyNdarrayFloat32,
                Self::NumpyNdarrayInt64,
                Self::NumpyNdarrayBool,
            ],
            Self::NumpyNdarrayInt64 => &[
                Self::NumpyNdarrayInt32,
                Self::NumpyNdarrayFloat64,
                Self::NumpyNdarrayFloat32,
                Self::NumpyNdarrayBool,
            ],
            Self::NumpyNdarrayInt32 => &[
                Self::NumpyNdarrayInt64,
                Self::NumpyNdarrayFloat64,
                Self::NumpyNdarrayFloat32,
                Self::NumpyNdarrayBool,
            ],
            Self::NumpyNdarrayBool => &[
                Self::NumpyNdarrayFloat64,
                Self::NumpyNdarrayInt64,
                Self::NumpyNdarrayFloat32,
            ],
            // An unknown shape is assignable to both, so each rank conflicts with the other.
            Self::NumpyNdarray1d => &[Self::NumpyNdarray2d],
            Self::NumpyNdarray2d => &[Self::NumpyNdarray1d],
            Self::NumpyFloat64 => &[
                Self::NumpyFloat32,
                Self::NumpyFloat16,
                Self::NumpyInt64,
                Self::NumpyBool,
            ],
            Self::NumpyFloat32 => &[
                Self::NumpyFloat64,
                Self::NumpyFloat16,
                Self::NumpyInt64,
                Self::NumpyBool,
            ],
            Self::NumpyFloat16 => &[
                Self::NumpyFloat64,
                Self::NumpyFloat32,
                Self::NumpyInt64,
                Self::NumpyBool,
            ],
            Self::NumpyInt64 => &[
                Self::NumpyInt32,
                Self::NumpyFloat64,
                Self::NumpyFloat32,
                Self::NumpyBool,
            ],
            Self::NumpyInt32 => &[
                Self::NumpyInt64,
                Self::NumpyFloat64,
                Self::NumpyFloat32,
                Self::NumpyBool,
            ],
            Self::NumpyBool => &[Self::NumpyFloat64, Self::NumpyInt64],
            _ => &[],
        }
    }
}

/// Kind of a reaching definition returned by [`ReachingDefResolution`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReachingDefKind {
    Assignment,
    AnnotatedAssignment,
    Parameter,
    Import,
    ImportFrom,
    For,
    Comprehension,
    WithItem,
    Function,
    Class,
    Other,
}

/// Owned summary of a single reaching definition site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReachingDefSite {
    pub file: File,
    pub range: TextRange,
    pub name: Option<String>,
    pub kind: ReachingDefKind,
}

/// Wrapper around `ty_python_semantic::DefinitionResolution` exposing completeness and scope flags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReachingDefResolution {
    pub definitions: Vec<ReachingDefSite>,
    pub identifies_all_bindings: bool,
    pub crosses_scope_declaration: bool,
}

impl ReachingDefResolution {
    /// Returns `true` when every binding path is identified and there is at least one definition.
    pub fn is_complete(&self) -> bool {
        self.identifies_all_bindings && !self.definitions.is_empty()
    }
}

/// Semantic/type provider trait abstracting `ty_python_semantic` queries for `xpx` rules.
pub trait TypeProvider {
    /// Checks whether `expr` is provably an instance assignable to `probe` (with sentinel and
    /// conflicting-dtype guards rejecting `Unknown`, `Any`, unresolved bases, `NDArray[Any]`,
    /// bare `np.ndarray`, partial dynamic dtypes, type-alias gradual unions, and class objects).
    fn matches_probe(&self, expr: &ast::Expr, probe: ProbeId) -> TypeEvidence;

    /// Resolves the exact nominal class FQN(s) of `expr` (rejecting `ty_extensions`,
    /// dynamic types, non-class definitions, and class literals).
    fn nominal_fqns(&self, expr: &ast::Expr) -> (Vec<NominalClassFqn>, TypeUncertainty);

    /// Extracts nominal class FQNs of inner generic type arguments using
    /// `Type::display(db, &env).to_string_parts()` (`TypeDetail::Type`) without string parsing.
    fn display_detail_fqns(&self, expr: &ast::Expr) -> (Vec<NominalClassFqn>, TypeUncertainty);

    /// Returns a human-readable type display label for diagnostics/evidence.
    fn display_type(&self, expr: &ast::Expr) -> Option<String>;

    /// Resolves CFG-aware reaching definitions for a variable load `name`.
    fn reaching_definitions(&self, name: &ast::ExprName) -> Option<ReachingDefResolution>;

    /// Returns `true` if the underlying `SemanticModel` has been lazily initialized.
    fn is_semantic_model_initialized(&self) -> bool;
}

/// `ty_python_semantic` implementation of [`TypeProvider`] built strictly on public `0.0.25` APIs.
pub struct TyTypeProvider<'db> {
    db: &'db XpxDb,
    program_file: ProgramFile<'db>,
    model: OnceCell<SemanticModel<'db>>,
    probe_cache: RefCell<FxHashMap<ProbeId, Option<Type<'db>>>>,
}

struct ProbeContext<'a, 'db> {
    env: &'a ProgramEnvironment<'db>,
    probe_id: ProbeId,
    target: Type<'db>,
    sentinel: Type<'db>,
    conflicts: &'a [Type<'db>],
    remaining_budget: usize,
    memo: FxHashMap<Type<'db>, MemberMatch>,
}

struct FqnVisitState<'db> {
    remaining_budget: usize,
    memo: FxHashMap<Type<'db>, TypeUncertainty>,
    fqns: Vec<NominalClassFqn>,
}

impl<'db> TyTypeProvider<'db> {
    pub fn new(db: &'db XpxDb, program_file: ProgramFile<'db>) -> Self {
        Self {
            db,
            program_file,
            model: OnceCell::new(),
            probe_cache: RefCell::new(FxHashMap::default()),
        }
    }

    pub fn db(&self) -> &'db XpxDb {
        self.db
    }

    pub fn program_file(&self) -> ProgramFile<'db> {
        self.program_file
    }

    /// Lazily constructs and returns the [`SemanticModel`] for this file.
    pub fn model(&self) -> &SemanticModel<'db> {
        self.model
            .get_or_init(|| SemanticModel::new(self.db, self.program_file))
    }

    /// Infers the raw `ty` [`Type`] for `expr`.
    pub fn inferred_type(&self, expr: &ast::Expr) -> Option<Type<'db>> {
        expr.inferred_type(self.model())
    }

    /// Require one concrete binding in the imported first-party module itself.
    pub(crate) fn workspace_symbol(&self, attr: &ast::ExprAttribute) -> Option<Evidence> {
        let db = self.db;
        let Type::ModuleLiteral(literal) = self.inferred_type(&attr.value)? else {
            return None;
        };
        let mut module = literal.module(db);
        let file = module.file(db)?;
        if file.is_stub(db) {
            module = ty_module_resolver::stub_file_to_real_module(
                db,
                db.program_file(file).resolver_file(db),
            )?;
        }
        let file = super::module_effects::first_party_runtime_file(db, module)?;
        if file == self.program_file.file(db) {
            return None;
        }
        let parsed = parsed_module(db, db.program_file(file).python_file(db)).load(db);
        if !parsed.errors().is_empty() {
            return None;
        }
        let mut bindings = runtime_bindings(db, file, &attr.attr, &parsed);
        let definition = bindings.next()??;
        if bindings.next().is_some() {
            return None;
        }
        let range = definition.focus_range(db, &parsed).range();
        let symbol = format!("{}.{} is bound here", module.name(db), attr.attr);
        Some(
            Evidence::new(range, Fact::Note(symbol)).with_origin(evidence_origin(db, file, range)?),
        )
    }

    /// Returns raw reaching `Definition` handles for same-file AST inspection.
    pub fn raw_reaching_definitions(
        &self,
        name: &ast::ExprName,
    ) -> Option<(Vec<Definition<'db>>, bool, bool)> {
        let res = self.model().reaching_definitions(name)?;
        Some((
            res.definitions().to_vec(),
            res.identifies_all_bindings(),
            res.crosses_scope_declaration(),
        ))
    }

    /// Returns the attribute path of `expr` below the library module `root`, such as `linalg.norm`
    /// for `np.linalg.norm`. The base must be inferred as that exact module, so rebound aliases,
    /// ambiguous imports and first-party modules that shadow the library return `None`.
    pub fn library_member(&self, expr: &ast::Expr, root: &str) -> Option<String> {
        let mut path = Vec::new();
        let mut base = expr;
        while let ast::Expr::Attribute(attr) = base {
            path.push(attr.attr.as_str());
            base = &attr.value;
        }
        if path.is_empty() || !base.is_name_expr() {
            return None;
        }
        let env = self.db.program_environment();
        let TypeDefinition::Module(module) = self.inferred_type(base)?.definition(self.db, &env)?
        else {
            return None;
        };
        let submodule = module.name(self.db).as_str().strip_prefix(root)?;
        if is_shadowed_library_module(self.db, root) {
            return None;
        }
        if let Some(submodule) = submodule.strip_prefix('.') {
            path.push(submodule);
        } else if !submodule.is_empty() {
            return None;
        }
        path.reverse();
        Some(path.join("."))
    }

    /// Class attributes as well as instance attributes can replace a dtype property.
    pub(crate) fn may_be_polars_array_or_class(&self, expr: &ast::Expr) -> bool {
        let Some(ty) = self.inferred_type(expr) else {
            return true;
        };
        let env = self.db.program_environment();
        let Some(array) = self.resolve_probe_type(ProbeId::PolarsArray) else {
            return true;
        };
        let members = match ty {
            Type::Union(union) => union.elements(self.db),
            _ => std::slice::from_ref(&ty),
        };
        members.iter().any(|&member| {
            member.is_assignable_to(self.db, &env, array)
                || (is_class_object_type(member)
                    && nominal_class_fqn_of_type(self.db, &env, member)
                        .is_none_or(|class| class.matches("polars.datatypes.classes", "Array")))
        })
    }

    /// A removed member may be absent, or still present in an older library.
    /// A concrete definition elsewhere is a different API, even on a subclass.
    pub(crate) fn has_foreign_member(&self, attr: &ast::ExprAttribute, root: &str) -> bool {
        let definitions = ty_python_semantic::definitions_for_attribute(self.model(), attr);
        self.has_foreign_definition(&definitions, root)
    }

    pub(crate) fn has_foreign_operator(&self, bin: &ast::ExprBinOp, root: &str) -> bool {
        ty_python_semantic::definitions_for_bin_op(self.model(), bin)
            .is_some_and(|(definitions, _)| self.has_foreign_definition(&definitions, root))
    }

    fn has_foreign_definition(
        &self,
        definitions: &[ty_python_semantic::ResolvedDefinition<'db>],
        root: &str,
    ) -> bool {
        definitions.iter().any(|resolved| {
            resolved
                .definition()
                .and_then(|def| {
                    file_to_module(self.db, def.program_file(self.db).resolver_file(self.db))
                })
                .is_none_or(|module| module.name(self.db).components().next() != Some(root))
        })
    }

    /// Whether a first-party module replaces the library `root`.
    pub(crate) fn is_shadowed(&self, root: &str) -> bool {
        is_shadowed_library_module(self.db, root)
    }

    /// Resolves a nominal instance probe [`Type`] from `_xpx_probes.pyi` using public `HasType`
    /// on the probe function's typed parameter. Rejects probes hijacked by first-party shadowing
    /// (e.g., a local `polars.py` defining `class LazyFrame`).
    pub fn resolve_probe_type(&self, probe: ProbeId) -> Option<Type<'db>> {
        if let Some(cached) = self.probe_cache.borrow().get(&probe).copied() {
            return cached;
        }
        let resolved = self.compute_probe_type(probe);
        self.probe_cache.borrow_mut().insert(probe, resolved);
        resolved
    }

    fn compute_probe_type(&self, probe: ProbeId) -> Option<Type<'db>> {
        let env = self.db.program_environment();
        // Verify the probe's root library itself is not shadowed by first-party code or a
        // non-stub runtime module in `extra_paths` (catches `polars.py` re-exporting `LazyFrame = int`
        // as well as `extra_paths/polars.py`, while allowing `extra_paths/polars-stubs/`).
        if let Some(lib_root) = probe.library_root()
            && is_shadowed_library_module(self.db, lib_root)
        {
            return None;
        }

        let probes_file = self.db.probes_file()?;
        let probes_program_file = self.db.program_file(probes_file);
        let parsed = parsed_module(self.db, probes_program_file.python_file(self.db)).load(self.db);
        let probes_model = SemanticModel::new(self.db, probes_program_file);
        let fn_name = probe.probe_fn_name();

        for stmt in &parsed.syntax().body {
            let ast::Stmt::FunctionDef(func) = stmt else {
                continue;
            };
            if func.name.as_str() != fn_name {
                continue;
            }
            let param = func.parameters.args.first()?;
            let ty = unwrap_alias_and_recursive(
                self.db,
                &env,
                param.parameter.inferred_type(&probes_model)?,
            )?;
            // An unknown or shadowed arm makes the entire target unreliable.
            let members = match ty {
                Type::Union(union) => union.elements(self.db),
                _ => std::slice::from_ref(&ty),
            };
            if members.iter().any(|&member| {
                is_dynamic_or_unresolved(member)
                    || is_internal_extension_type(self.db, &env, member)
                    || (probe != ProbeId::Sentinel
                        && is_shadowed_defined_type(self.db, &env, member))
            }) {
                return None;
            }
            return Some(ty);
        }
        None
    }

    /// Evaluates a type (unwrapping `TypeAlias`/`Recursive`, decomposing `Union` and
    /// `Intersection`) against `target` under sentinel and conflicting-dtype guards, with a
    /// query-wide visit budget, recursion depth bound, and memoization against shared alias DAGs.
    fn eval_probe_match(
        &self,
        ctx: &mut ProbeContext<'_, 'db>,
        raw_ty: Type<'db>,
        depth: usize,
    ) -> MemberMatch {
        if let Some(&cached) = ctx.memo.get(&raw_ty) {
            return cached;
        }
        if ctx.remaining_budget == 0 || depth >= MAX_PROBE_RECURSION_DEPTH {
            return MemberMatch::Dynamic;
        }
        ctx.remaining_budget -= 1;
        // Seed conservatively before recursing so cycles fail closed.
        ctx.memo.insert(raw_ty, MemberMatch::Dynamic);

        let Some(member) = unwrap_alias_and_recursive(self.db, ctx.env, raw_ty) else {
            return MemberMatch::Dynamic;
        };
        let result = if is_dynamic_or_unresolved(member) || matches!(member, Type::TypeVar(_)) {
            MemberMatch::Dynamic
        } else if is_class_object_type(member) {
            MemberMatch::ClassObject
        } else if let Type::Union(union) = member {
            self.eval_union_match(ctx, union, depth + 1)
        } else if let Type::Intersection(intersection) = member {
            self.eval_intersection_match(ctx, member, intersection, depth + 1)
        } else if member.is_assignable_to(self.db, ctx.env, ctx.sentinel) {
            // Mandatory gradual-typing sentinel guard: rejects Unknown, Any, `class C(Unresolved)`.
            MemberMatch::Dynamic
        } else if !member.is_assignable_to(self.db, ctx.env, ctx.target) {
            MemberMatch::Unmatched
        } else if ctx
            .conflicts
            .iter()
            .any(|&conflict| member.is_assignable_to(self.db, ctx.env, conflict))
        {
            // Conflicting-dtype guard: rejects `NDArray[Any]`, bare `np.ndarray`, `NDArray[np.floating]`, etc.
            MemberMatch::Dynamic
        } else if ctx.probe_id.is_ndarray_dtype_probe()
            && has_gradual_union_in_dtype_details(self.db, ctx.env, member)
        {
            // Guard against covariant gradual union inside dtype (e.g., `NDArray[np.float64 | Any]`).
            MemberMatch::Dynamic
        } else {
            MemberMatch::Matched
        };

        ctx.memo.insert(raw_ty, result);
        result
    }

    fn eval_union_match(
        &self,
        ctx: &mut ProbeContext<'_, 'db>,
        union: ty_python_semantic::types::UnionType<'db>,
        depth: usize,
    ) -> MemberMatch {
        let elements = union.elements(self.db);
        if elements.is_empty() {
            return MemberMatch::Unresolved;
        }
        let mut matched_any = false;
        let mut saw_dynamic = false;
        let mut saw_unmatched = false;
        for &elem in elements {
            match self.eval_probe_match(ctx, elem, depth) {
                MemberMatch::Matched => matched_any = true,
                MemberMatch::Dynamic | MemberMatch::PartialUnion | MemberMatch::Unresolved => {
                    saw_dynamic = true;
                }
                MemberMatch::MixedUnion | MemberMatch::ClassObject | MemberMatch::Unmatched => {
                    saw_unmatched = true;
                }
            }
        }
        if matched_any && !saw_dynamic && !saw_unmatched {
            MemberMatch::Matched
        } else if matched_any && saw_dynamic {
            MemberMatch::PartialUnion
        } else if matched_any && saw_unmatched {
            MemberMatch::MixedUnion
        } else if saw_dynamic {
            MemberMatch::Dynamic
        } else {
            MemberMatch::Unmatched
        }
    }

    fn eval_intersection_match(
        &self,
        ctx: &mut ProbeContext<'_, 'db>,
        whole: Type<'db>,
        intersection: ty_python_semantic::types::IntersectionType<'db>,
        depth: usize,
    ) -> MemberMatch {
        // First confirm the whole intersection (including any negative constraints) is assignable
        // to `target`, then require at least one concrete positive member to pass the sentinel- and
        // conflict-guarded check. This accepts `Unknown & pl.LazyFrame` (from `isinstance`) while
        // rejecting `Unknown & ~int` or `Any & ~pl.LazyFrame`.
        if !whole.is_assignable_to(self.db, ctx.env, ctx.target) {
            return MemberMatch::Unmatched;
        }
        let mut saw_dynamic = false;
        for pos in intersection.iter_positive(self.db) {
            match self.eval_probe_match(ctx, pos, depth) {
                MemberMatch::Matched => return MemberMatch::Matched,
                MemberMatch::Dynamic | MemberMatch::PartialUnion => saw_dynamic = true,
                MemberMatch::MixedUnion
                | MemberMatch::ClassObject
                | MemberMatch::Unmatched
                | MemberMatch::Unresolved => {}
            }
        }
        if saw_dynamic {
            MemberMatch::Dynamic
        } else {
            MemberMatch::Unmatched
        }
    }

    fn collect_member_fqns(
        &self,
        env: &ProgramEnvironment<'db>,
        raw_ty: Type<'db>,
        state: &mut FqnVisitState<'db>,
        depth: usize,
    ) -> TypeUncertainty {
        if let Some(&cached) = state.memo.get(&raw_ty) {
            return cached;
        }
        if state.remaining_budget == 0 || depth >= MAX_PROBE_RECURSION_DEPTH {
            return TypeUncertainty::Dynamic;
        }
        state.remaining_budget -= 1;
        // Seed conservatively before recursing so cycles fail closed and repeated dynamic/unresolved
        // members in a shared alias DAG preserve their actual uncertainty instead of flipping concrete.
        state.memo.insert(raw_ty, TypeUncertainty::Dynamic);

        let result = match unwrap_alias_and_recursive(self.db, env, raw_ty) {
            None => TypeUncertainty::Dynamic,
            Some(ty) if is_dynamic_or_unresolved(ty) || matches!(ty, Type::TypeVar(_)) => {
                if matches!(ty, Type::Dynamic(_) | Type::TypeVar(_)) {
                    TypeUncertainty::Dynamic
                } else {
                    TypeUncertainty::Unresolved
                }
            }
            Some(ty) if is_class_object_type(ty) => TypeUncertainty::ClassObjectNotInstance,
            Some(Type::Union(union)) => {
                let mut saw_dynamic = false;
                let mut saw_concrete = false;
                for &elem in union.elements(self.db) {
                    let u = self.collect_member_fqns(env, elem, state, depth + 1);
                    if u == TypeUncertainty::None {
                        saw_concrete = true;
                    } else {
                        saw_dynamic = true;
                    }
                }
                if saw_dynamic && saw_concrete {
                    TypeUncertainty::PartialUnion
                } else if saw_dynamic {
                    TypeUncertainty::Dynamic
                } else {
                    TypeUncertainty::None
                }
            }
            Some(Type::Intersection(intersection)) => {
                let mut found = false;
                let mut saw_dynamic = false;
                for pos in intersection.iter_positive(self.db) {
                    match self.collect_member_fqns(env, pos, state, depth + 1) {
                        TypeUncertainty::None => found = true,
                        TypeUncertainty::Dynamic | TypeUncertainty::PartialUnion => {
                            saw_dynamic = true;
                        }
                        _ => {}
                    }
                }
                if found {
                    TypeUncertainty::None
                } else if saw_dynamic {
                    TypeUncertainty::Dynamic
                } else {
                    TypeUncertainty::Unresolved
                }
            }
            Some(ty) => {
                if let Some(fqn) = nominal_class_fqn_of_type(self.db, env, ty) {
                    if !state.fqns.contains(&fqn) {
                        state.fqns.push(fqn);
                    }
                    TypeUncertainty::None
                } else {
                    TypeUncertainty::Unresolved
                }
            }
        };

        state.memo.insert(raw_ty, result);
        result
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MemberMatch {
    Matched,
    Dynamic,
    PartialUnion,
    MixedUnion,
    ClassObject,
    Unmatched,
    Unresolved,
}

impl TypeProvider for TyTypeProvider<'_> {
    fn matches_probe(&self, expr: &ast::Expr, probe: ProbeId) -> TypeEvidence {
        let Some(ty) = self.inferred_type(expr) else {
            return TypeEvidence::unmatched(
                TypeUncertainty::Unresolved,
                Vec::new(),
                None,
                Some("expression has no inferred type".to_string()),
            );
        };
        let env = self.db.program_environment();
        let display = Some(ty.display(self.db, &env).to_string());

        let Some(sentinel) = self.resolve_probe_type(ProbeId::Sentinel) else {
            return TypeEvidence::unmatched(
                TypeUncertainty::MissingProbe,
                Vec::new(),
                display,
                Some("sentinel probe unavailable".to_string()),
            );
        };
        let Some(target) = self.resolve_probe_type(probe) else {
            return TypeEvidence::unmatched(
                TypeUncertainty::MissingProbe,
                Vec::new(),
                display,
                Some(format!("probe `{probe:?}` unavailable in environment")),
            );
        };

        let mut conflicts = Vec::new();
        for &conflict_id in probe.conflicting_probes() {
            let Some(conflict_ty) = self.resolve_probe_type(conflict_id) else {
                return TypeEvidence::unmatched(
                    TypeUncertainty::MissingProbe,
                    Vec::new(),
                    display,
                    Some(format!("conflicting probe `{conflict_id:?}` unavailable")),
                );
            };
            conflicts.push(conflict_ty);
        }

        let mut fqn_state = FqnVisitState {
            remaining_budget: MAX_PROBE_TYPE_VISITS,
            memo: FxHashMap::default(),
            fqns: Vec::new(),
        };
        let _ = self.collect_member_fqns(&env, ty, &mut fqn_state, 0);
        let fqns = fqn_state.fqns;

        let mut ctx = ProbeContext {
            env: &env,
            probe_id: probe,
            target,
            sentinel,
            conflicts: &conflicts,
            remaining_budget: MAX_PROBE_TYPE_VISITS,
            memo: FxHashMap::default(),
        };
        match self.eval_probe_match(&mut ctx, ty, 0) {
            MemberMatch::Matched => TypeEvidence::matched_with(fqns, display, None),
            MemberMatch::Dynamic => TypeEvidence::unmatched(
                TypeUncertainty::Dynamic,
                fqns,
                display,
                Some("rejected gradual/dynamic or ambiguous generic type".to_string()),
            ),
            MemberMatch::PartialUnion => {
                TypeEvidence::unmatched(TypeUncertainty::PartialUnion, fqns, display, None)
            }
            MemberMatch::MixedUnion => {
                TypeEvidence::unmatched(TypeUncertainty::MixedUnion, fqns, display, None)
            }
            MemberMatch::ClassObject => TypeEvidence::unmatched(
                TypeUncertainty::ClassObjectNotInstance,
                fqns,
                display,
                Some("expression is a class object, not an instance".to_string()),
            ),
            MemberMatch::Unresolved => {
                TypeEvidence::unmatched(TypeUncertainty::Unresolved, fqns, display, None)
            }
            MemberMatch::Unmatched => {
                TypeEvidence::unmatched(TypeUncertainty::None, fqns, display, None)
            }
        }
    }

    fn nominal_fqns(&self, expr: &ast::Expr) -> (Vec<NominalClassFqn>, TypeUncertainty) {
        let Some(ty) = self.inferred_type(expr) else {
            return (Vec::new(), TypeUncertainty::Unresolved);
        };
        let env = self.db.program_environment();
        let mut fqn_state = FqnVisitState {
            remaining_budget: MAX_PROBE_TYPE_VISITS,
            memo: FxHashMap::default(),
            fqns: Vec::new(),
        };
        let uncertainty = self.collect_member_fqns(&env, ty, &mut fqn_state, 0);
        (fqn_state.fqns, uncertainty)
    }

    fn display_detail_fqns(&self, expr: &ast::Expr) -> (Vec<NominalClassFqn>, TypeUncertainty) {
        let Some(ty) = self.inferred_type(expr) else {
            return (Vec::new(), TypeUncertainty::Unresolved);
        };
        let env = self.db.program_environment();
        let Some(unwrapped) = unwrap_alias_and_recursive(self.db, &env, ty) else {
            return (Vec::new(), TypeUncertainty::Dynamic);
        };
        if is_dynamic_or_unresolved(unwrapped) {
            return (Vec::new(), TypeUncertainty::Dynamic);
        }
        let parts = unwrapped.display(self.db, &env).to_string_parts();
        let mut fqns = Vec::new();
        let mut saw_dynamic = false;
        for detail in parts.details {
            let TypeDetail::Type(inner_ty) = detail else {
                continue;
            };
            if is_dynamic_or_unresolved(inner_ty) {
                saw_dynamic = true;
                continue;
            }
            if let Some(fqn) = nominal_class_fqn_of_type(self.db, &env, inner_ty)
                && !fqns.contains(&fqn)
            {
                fqns.push(fqn);
            }
        }
        let uncertainty = if saw_dynamic {
            TypeUncertainty::Dynamic
        } else if fqns.is_empty() {
            TypeUncertainty::Unresolved
        } else {
            TypeUncertainty::None
        };
        (fqns, uncertainty)
    }

    fn display_type(&self, expr: &ast::Expr) -> Option<String> {
        let ty = self.inferred_type(expr)?;
        let env = self.db.program_environment();
        Some(ty.display(self.db, &env).to_string())
    }

    fn reaching_definitions(&self, name: &ast::ExprName) -> Option<ReachingDefResolution> {
        let res = self.model().reaching_definitions(name)?;
        let mut sites = Vec::with_capacity(res.definitions().len());
        for &def in res.definitions() {
            let file = def.file(self.db);
            let parsed = parsed_module(self.db, def.python_file(self.db)).load(self.db);
            let range = def.full_range(self.db, &parsed).range();
            let name = def.name(self.db);
            let kind = classify_definition_kind(def.kind(self.db));
            sites.push(ReachingDefSite {
                file,
                range,
                name,
                kind,
            });
        }
        Some(ReachingDefResolution {
            definitions: sites,
            identifies_all_bindings: res.identifies_all_bindings(),
            crosses_scope_declaration: res.crosses_scope_declaration(),
        })
    }

    fn is_semantic_model_initialized(&self) -> bool {
        self.model.get().is_some()
    }
}

/// Extracts the RHS value expression of a same-file reaching `Definition`, if it is a plain or
/// annotated assignment without tuple/sequence unpacking.
pub fn same_file_definition_value<'ast>(
    db: &XpxDb,
    target_file: File,
    parsed: &'ast ParsedModuleRef,
    def: Definition<'_>,
) -> Option<&'ast ast::Expr> {
    if def.file(db) != target_file {
        return None;
    }
    match def.kind(db) {
        DefinitionKind::Assignment(assign) => {
            if assign.unpack().is_some() {
                return None;
            }
            Some(assign.value(parsed))
        }
        DefinitionKind::AnnotatedAssignment(ann) => ann.value(parsed),
        _ => None,
    }
}

fn unwrap_alias_and_recursive<'db>(
    db: &'db dyn SemanticDb,
    env: &ProgramEnvironment<'db>,
    mut ty: Type<'db>,
) -> Option<Type<'db>> {
    let mut seen: FxHashSet<Type<'db>> = FxHashSet::default();
    for _ in 0..MAX_TYPE_UNWRAP_DEPTH {
        if !seen.insert(ty) {
            return None;
        }
        match ty {
            Type::TypeAlias(alias) => {
                ty = alias.value_type(db);
            }
            Type::Recursive(recursive) => {
                let unfolded = recursive.unfold(db, env).into_type();
                if unfolded == ty {
                    return None;
                }
                ty = unfolded;
            }
            _ => return Some(ty),
        }
    }
    None
}

/// Inspects structured `Type::display().to_string_parts().details` for an ndarray type to reject
/// gradual unions inside the dtype parameter (such as `NDArray[np.float64 | Any]`).
fn has_gradual_union_in_dtype_details<'db>(
    db: &'db dyn SemanticDb,
    env: &ProgramEnvironment<'db>,
    ty: Type<'db>,
) -> bool {
    let parts = ty.display(db, env).to_string_parts();
    let mut after_dtype = false;
    for detail in parts.details {
        let TypeDetail::Type(inner) = detail else {
            continue;
        };
        if let Some(fqn) = nominal_class_fqn_of_type(db, env, inner)
            && fqn.name == "dtype"
        {
            after_dtype = true;
            continue;
        }
        if after_dtype {
            let Some(unwrapped) = unwrap_alias_and_recursive(db, env, inner) else {
                return true;
            };
            if is_dynamic_or_unresolved(unwrapped)
                || matches!(unwrapped, Type::Union(_) | Type::TypeVar(_))
            {
                return true;
            }
        }
    }
    false
}

fn is_dynamic_or_unresolved(ty: Type<'_>) -> bool {
    matches!(
        ty,
        Type::Dynamic(_) | Type::Divergent(_) | Type::Never | Type::RecursiveVar(_)
    )
}

fn is_class_object_type(ty: Type<'_>) -> bool {
    matches!(
        ty,
        Type::ClassLiteral(_) | Type::SubclassOf(_) | Type::GenericAlias(_)
    )
}

fn is_internal_extension_module(mod_name: &str) -> bool {
    mod_name == "ty_extensions" || mod_name.starts_with("ty_extensions.")
}

fn is_internal_extension_type<'db>(
    db: &'db dyn SemanticDb,
    env: &ProgramEnvironment<'db>,
    ty: Type<'db>,
) -> bool {
    let Some(type_def) = ty.definition(db, env) else {
        return false;
    };
    let Some(def) = type_def.definition() else {
        return false;
    };
    let Some(module) = file_to_module(db, def.program_file(db).resolver_file(db)) else {
        return false;
    };
    is_internal_extension_module(module.name(db).as_str())
}

fn is_shadowed_module_origin(db: &XpxDb, module: ty_module_resolver::Module<'_>) -> bool {
    let Some(sp) = module.search_path(db) else {
        return false;
    };
    if sp.is_first_party() {
        return true;
    }
    // Reject non-stub runtime `.py` files loaded from `extra_paths`, while still allowing
    // legitimate stub directories (`.pyi` / `*-stubs`) mounted via `extra_paths`.
    let is_extra_root = sp
        .as_system_path()
        .is_some_and(|sys| db.extra_paths().iter().any(|extra| extra.as_path() == sys));
    is_extra_root && module.file(db).is_some_and(|f| !f.is_stub(db))
}

fn is_shadowed_library_module(db: &XpxDb, lib_root: &str) -> bool {
    let Some(mod_name) = ModuleName::new(lib_root) else {
        return false;
    };
    let resolver_env = db.program().resolver_environment(db);
    let Some(module) = resolve_module_confident(db, resolver_env, &mod_name) else {
        return false;
    };
    is_shadowed_module_origin(db, module)
}

fn is_shadowed_defined_type<'db>(
    db: &'db XpxDb,
    env: &ProgramEnvironment<'db>,
    ty: Type<'db>,
) -> bool {
    let Some(type_def) = ty.definition(db, env) else {
        return false;
    };
    let Some(def) = type_def.definition() else {
        return false;
    };
    let Some(module) = file_to_module(db, def.program_file(db).resolver_file(db)) else {
        return false;
    };
    is_shadowed_module_origin(db, module)
}

fn nominal_class_fqn_of_type<'db>(
    db: &'db dyn SemanticDb,
    env: &ProgramEnvironment<'db>,
    ty: Type<'db>,
) -> Option<NominalClassFqn> {
    if is_dynamic_or_unresolved(ty)
        || matches!(
            ty,
            Type::FunctionLiteral(_)
                | Type::ModuleLiteral(_)
                | Type::BoundMethod(_)
                | Type::SpecialForm(_)
        )
    {
        return None;
    }
    let type_def = ty.definition(db, env)?;
    let (TypeDefinition::StaticClass(def) | TypeDefinition::DynamicClass(def)) = type_def else {
        return None;
    };
    let module = file_to_module(db, def.program_file(db).resolver_file(db))?;
    let mod_name = module.name(db).as_str();
    if is_internal_extension_module(mod_name) {
        return None;
    }
    let name = def.name(db)?;
    Some(NominalClassFqn {
        module: mod_name.to_string(),
        name,
    })
}

fn classify_definition_kind(kind: &DefinitionKind<'_>) -> ReachingDefKind {
    match kind {
        DefinitionKind::Assignment(_) => ReachingDefKind::Assignment,
        DefinitionKind::AnnotatedAssignment(_) => ReachingDefKind::AnnotatedAssignment,
        DefinitionKind::Parameter(_) | DefinitionKind::LambdaParameter(_) => {
            ReachingDefKind::Parameter
        }
        DefinitionKind::Import(_) => ReachingDefKind::Import,
        DefinitionKind::ImportFrom(_)
        | DefinitionKind::ImportFromSubmodule(_)
        | DefinitionKind::StarImport(_) => ReachingDefKind::ImportFrom,
        DefinitionKind::For(_) => ReachingDefKind::For,
        DefinitionKind::Comprehension(_) => ReachingDefKind::Comprehension,
        DefinitionKind::WithItem(_) => ReachingDefKind::WithItem,
        DefinitionKind::Function(_) => ReachingDefKind::Function,
        DefinitionKind::Class(_) => ReachingDefKind::Class,
        _ => ReachingDefKind::Other,
    }
}
