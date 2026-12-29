pub(crate) mod architecture;
pub mod db;
pub(crate) mod engine;
pub mod facts;
pub mod key_provenance;
pub mod module_effects;
pub mod numpy_facts;
pub mod overlay;
pub mod provenance;
pub mod provider;
pub mod stubs;

pub use db::{
    EnvironmentMode, FixLoopOutcome, LoadedTargetFile, ParsedHandle, TargetLoadError, TyConfig,
    XpxDb, apply_fix_loop_with_db, build_ty_rayon_pool, derive_src_roots, is_ipynb_path,
};
pub use engine::{check_fixture_hermetic, check_source_hermetic};
pub use facts::{FileFacts, ObjectLibrary};
pub use key_provenance::{JoinKeyEvidence, prove_join_keys};
pub use module_effects::{
    EffectCertainty, ImportWalkStatus, ImportedSideEffects, PandasPlottingBackend,
    collect_imported_side_effects,
};
pub use numpy_facts::{
    ArrayDtype, ArrayFacts, DiagonalRewriteEvidence, DiagonalSide, ShapeCompatibility, ValueKind,
    array_facts, diagonal_product_evidence,
};
pub use overlay::OverlaySystem;
pub use provenance::{
    CallerArgProvenance, expr_matches_probe_with_caller_propagation, has_prior_method_call,
    prove_parameter_via_callers, unique_reaching_call,
};
pub use provider::{
    NominalClassFqn, ProbeId, ReachingDefKind, ReachingDefResolution, ReachingDefSite,
    TyTypeProvider, TypeEvidence, TypeProvider, TypeUncertainty, same_file_definition_value,
};
pub use stubs::{
    BUNDLED_STUB_LIBRARIES, BUNDLED_STUBS, PROBES_FILE_NAME, PROBES_MODULE_NAME, UNIX_STUB_ROOT,
    WINDOWS_STUB_ROOT, format_virtual_stub_path, join_virtual_stub_path,
    select_conditional_stub_libraries, virtual_stub_root, virtual_stub_root_for,
};
