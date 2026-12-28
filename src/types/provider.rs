use std::cell::{OnceCell, RefCell};

use ruff_db::files::File;
use ruff_db::parsed::{ParsedModuleRef, parsed_module};
use ruff_python_ast as ast;
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::FxHashMap;
use ty_module_resolver::file_to_module;
use ty_python_core::ProgramFile;
use ty_python_core::definition::{Definition, DefinitionKind};
use ty_python_semantic::types::{ProgramEnvironment, Type, TypeDetail};
use ty_python_semantic::{Db as SemanticDb, HasType, SemanticModel};

use crate::types::db::XpxDb;

/// Canonical nominal class fully-qualified name (`module`, `name`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    NumpyNdarrayFloat64,
    NumpyNdarrayFloat32,
    NumpyNdarrayInt64,
    NumpyNdarrayBool,
    NumpyFloat64,
    NumpyFloat32,
    NumpyInt64,
    NumpyBool,
    PandasDataFrame,
    PandasSeries,
    PlotlyFigure,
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
            Self::NumpyNdarrayFloat64 => "_probe_np_ndarray_float64",
            Self::NumpyNdarrayFloat32 => "_probe_np_ndarray_float32",
            Self::NumpyNdarrayInt64 => "_probe_np_ndarray_int64",
            Self::NumpyNdarrayBool => "_probe_np_ndarray_bool",
            Self::NumpyFloat64 => "_probe_np_float64",
            Self::NumpyFloat32 => "_probe_np_float32",
            Self::NumpyInt64 => "_probe_np_int64",
            Self::NumpyBool => "_probe_np_bool",
            Self::PandasDataFrame => "_probe_pd_dataframe",
            Self::PandasSeries => "_probe_pd_series",
            Self::PlotlyFigure => "_probe_plotly_figure",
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

    /// Returns conflicting dtype probes that a genuine specialized array/scalar MUST NOT match.
    ///
    /// Rejects `NDArray[Any]` and bare `np.ndarray`, which are assignable to every dtype probe.
    const fn conflicting_probes(self) -> &'static [Self] {
        match self {
            Self::NumpyNdarrayFloat64 => &[
                Self::NumpyNdarrayInt64,
                Self::NumpyNdarrayFloat32,
                Self::NumpyNdarrayBool,
            ],
            Self::NumpyNdarrayFloat32 => &[
                Self::NumpyNdarrayInt64,
                Self::NumpyNdarrayFloat64,
                Self::NumpyNdarrayBool,
            ],
            Self::NumpyNdarrayInt64 => &[
                Self::NumpyNdarrayFloat64,
                Self::NumpyNdarrayFloat32,
                Self::NumpyNdarrayBool,
            ],
            Self::NumpyNdarrayBool => &[
                Self::NumpyNdarrayFloat64,
                Self::NumpyNdarrayInt64,
                Self::NumpyNdarrayFloat32,
            ],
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
    /// bare `np.ndarray`, and class objects).
    fn matches_probe(&self, expr: &ast::Expr, probe: ProbeId) -> TypeEvidence;

    /// Resolves the exact nominal class FQN(s) of `expr` (rejecting `ty_extensions._internal`,
    /// dynamic types, and class literals).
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

    /// Resolves a nominal instance probe [`Type`] from `_xpx_probes.pyi` using public `HasType`
    /// on the probe function's typed parameter.
    pub fn resolve_probe_type(&self, probe: ProbeId) -> Option<Type<'db>> {
        if let Some(cached) = self.probe_cache.borrow().get(&probe).copied() {
            return cached;
        }
        let resolved = self.compute_probe_type(probe);
        self.probe_cache.borrow_mut().insert(probe, resolved);
        resolved
    }

    fn compute_probe_type(&self, probe: ProbeId) -> Option<Type<'db>> {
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
            let ty = param.parameter.inferred_type(&probes_model)?;
            if is_dynamic_or_unresolved(ty) {
                return None;
            }
            // Also verify the probe itself did not resolve to `ty_extensions._internal`.
            let env = self.db.program_environment();
            if is_internal_extension_type(self.db, &env, ty) {
                return None;
            }
            return Some(ty);
        }
        None
    }

    /// Checks whether a single non-union `ty` matches `target` under sentinel + conflict guards.
    fn single_member_matches_probe(
        &self,
        env: &ProgramEnvironment<'db>,
        member: Type<'db>,
        target: Type<'db>,
        sentinel: Type<'db>,
        conflicts: &[Type<'db>],
    ) -> MemberMatch {
        if is_dynamic_or_unresolved(member) {
            return MemberMatch::Dynamic;
        }
        if is_class_object_type(member) {
            return MemberMatch::ClassObject;
        }
        // Handle intersections: positive intersection `A & B` matches if any positive member
        // matches cleanly and the intersection itself is not assignable to the sentinel.
        if let Type::Intersection(intersection) = member {
            if member.is_assignable_to(self.db, env, sentinel) {
                return MemberMatch::Dynamic;
            }
            for pos in intersection.iter_positive(self.db) {
                if matches!(
                    self.single_member_matches_probe(env, pos, target, sentinel, conflicts),
                    MemberMatch::Matched
                ) {
                    return MemberMatch::Matched;
                }
            }
            return MemberMatch::Unmatched;
        }

        // Mandatory gradual-typing sentinel guard: rejects Unknown, Any, and `class C(Unresolved)`.
        if member.is_assignable_to(self.db, env, sentinel) {
            return MemberMatch::Dynamic;
        }
        if !member.is_assignable_to(self.db, env, target) {
            return MemberMatch::Unmatched;
        }
        // Conflicting-dtype guard: rejects `NDArray[Any]` and bare `np.ndarray`.
        if conflicts
            .iter()
            .any(|&conflict| member.is_assignable_to(self.db, env, conflict))
        {
            return MemberMatch::Dynamic;
        }
        MemberMatch::Matched
    }

    fn collect_member_fqns(
        &self,
        env: &ProgramEnvironment<'db>,
        ty: Type<'db>,
        fqns: &mut Vec<NominalClassFqn>,
    ) -> TypeUncertainty {
        if is_dynamic_or_unresolved(ty) {
            return if matches!(ty, Type::Dynamic(_)) {
                TypeUncertainty::Dynamic
            } else {
                TypeUncertainty::Unresolved
            };
        }
        if is_class_object_type(ty) {
            return TypeUncertainty::ClassObjectNotInstance;
        }
        if let Type::Union(union) = ty {
            let mut saw_dynamic = false;
            let mut saw_concrete = false;
            for &elem in union.elements(self.db) {
                let u = self.collect_member_fqns(env, elem, fqns);
                if u == TypeUncertainty::None {
                    saw_concrete = true;
                } else {
                    saw_dynamic = true;
                }
            }
            return if saw_dynamic && saw_concrete {
                TypeUncertainty::PartialUnion
            } else if saw_dynamic {
                TypeUncertainty::Dynamic
            } else {
                TypeUncertainty::None
            };
        }
        if let Type::Intersection(intersection) = ty {
            let mut found = false;
            for pos in intersection.iter_positive(self.db) {
                if self.collect_member_fqns(env, pos, fqns) == TypeUncertainty::None {
                    found = true;
                }
            }
            return if found {
                TypeUncertainty::None
            } else {
                TypeUncertainty::Unresolved
            };
        }

        if let Some(fqn) = nominal_fqn_of_type(self.db, env, ty) {
            if !fqns.contains(&fqn) {
                fqns.push(fqn);
            }
            TypeUncertainty::None
        } else {
            TypeUncertainty::Unresolved
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MemberMatch {
    Matched,
    Dynamic,
    ClassObject,
    Unmatched,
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

        let mut fqns = Vec::new();
        let _ = self.collect_member_fqns(&env, ty, &mut fqns);

        if let Type::Union(union) = ty {
            let elements = union.elements(self.db);
            if elements.is_empty() {
                return TypeEvidence::unmatched(TypeUncertainty::Unresolved, fqns, display, None);
            }
            let mut matched_any = false;
            let mut saw_dynamic = false;
            let mut saw_unmatched = false;
            for &elem in elements {
                match self.single_member_matches_probe(&env, elem, target, sentinel, &conflicts) {
                    MemberMatch::Matched => matched_any = true,
                    MemberMatch::Dynamic => saw_dynamic = true,
                    MemberMatch::ClassObject | MemberMatch::Unmatched => saw_unmatched = true,
                }
            }
            if matched_any && !saw_dynamic && !saw_unmatched {
                return TypeEvidence::matched_with(fqns, display, None);
            }
            let uncertainty = if matched_any && saw_dynamic {
                TypeUncertainty::PartialUnion
            } else if matched_any && saw_unmatched {
                TypeUncertainty::MixedUnion
            } else if saw_dynamic {
                TypeUncertainty::Dynamic
            } else {
                TypeUncertainty::None
            };
            return TypeEvidence::unmatched(uncertainty, fqns, display, None);
        }

        match self.single_member_matches_probe(&env, ty, target, sentinel, &conflicts) {
            MemberMatch::Matched => TypeEvidence::matched_with(fqns, display, None),
            MemberMatch::Dynamic => TypeEvidence::unmatched(
                TypeUncertainty::Dynamic,
                fqns,
                display,
                Some("rejected gradual/dynamic or ambiguous generic type".to_string()),
            ),
            MemberMatch::ClassObject => TypeEvidence::unmatched(
                TypeUncertainty::ClassObjectNotInstance,
                fqns,
                display,
                Some("expression is a class object, not an instance".to_string()),
            ),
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
        let mut fqns = Vec::new();
        let uncertainty = self.collect_member_fqns(&env, ty, &mut fqns);
        (fqns, uncertainty)
    }

    fn display_detail_fqns(&self, expr: &ast::Expr) -> (Vec<NominalClassFqn>, TypeUncertainty) {
        let Some(ty) = self.inferred_type(expr) else {
            return (Vec::new(), TypeUncertainty::Unresolved);
        };
        if is_dynamic_or_unresolved(ty) {
            return (Vec::new(), TypeUncertainty::Dynamic);
        }
        let env = self.db.program_environment();
        let parts = ty.display(self.db, &env).to_string_parts();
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
            if let Some(fqn) = nominal_fqn_of_type(self.db, &env, inner_ty)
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
/// annotated assignment with a value.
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
        DefinitionKind::Assignment(assign) => Some(assign.value(parsed)),
        DefinitionKind::AnnotatedAssignment(ann) => ann.value(parsed),
        _ => None,
    }
}

fn is_dynamic_or_unresolved(ty: Type<'_>) -> bool {
    matches!(ty, Type::Dynamic(_) | Type::Divergent(_) | Type::Never)
}

fn is_class_object_type(ty: Type<'_>) -> bool {
    matches!(
        ty,
        Type::ClassLiteral(_) | Type::SubclassOf(_) | Type::GenericAlias(_)
    )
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
    let mod_name = module.name(db).as_str();
    mod_name == "ty_extensions._internal" || mod_name.starts_with("ty_extensions.")
}

fn nominal_fqn_of_type<'db>(
    db: &'db dyn SemanticDb,
    env: &ProgramEnvironment<'db>,
    ty: Type<'db>,
) -> Option<NominalClassFqn> {
    if is_dynamic_or_unresolved(ty)
        || matches!(
            ty,
            Type::FunctionLiteral(_) | Type::ModuleLiteral(_) | Type::BoundMethod(_)
        )
    {
        return None;
    }
    let type_def = ty.definition(db, env)?;
    let def = type_def.definition()?;
    let module = file_to_module(db, def.program_file(db).resolver_file(db))?;
    let mod_name = module.name(db).as_str();
    if mod_name == "ty_extensions._internal" || mod_name.starts_with("ty_extensions.") {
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
