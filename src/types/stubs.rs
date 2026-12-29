use std::collections::BTreeSet;

use ruff_db::system::{System, SystemPath, SystemPathBuf};

/// Platform-native absolute virtual root for bundled conditional fallback stubs on Unix.
pub const UNIX_STUB_ROOT: &str = "/__xpx_stubs__";

/// Platform-native absolute virtual root for bundled conditional fallback stubs on Windows.
pub const WINDOWS_STUB_ROOT: &str = r"C:\__xpx_stubs__";

/// Internal probe module mounted inside the virtual stub root.
pub const PROBES_MODULE_NAME: &str = "_xpx_probes";

/// Probe module filename inside the virtual stub root.
pub const PROBES_FILE_NAME: &str = "_xpx_probes.pyi";

/// Source text of the internal probe module.
pub const PROBES_STUB_CONTENT: &str = include_str!("../../stubs/_xpx_probes.pyi");

#[derive(Debug, Clone, Copy)]
pub struct BundledStubFile {
    pub library: &'static str,
    pub rel_path: &'static str,
    pub content: &'static str,
}

/// All libraries that ship conditional canonical fallback stubs in Phase 0.
pub const BUNDLED_STUB_LIBRARIES: &[&str] = &[
    "coreforecast",
    "cvxpy",
    "hierarchicalforecast",
    "lightgbm",
    "mlforecast",
    "numpy",
    "pandas",
    "plotly",
    "polars",
    "scipy",
    "skfolio",
    "sklearn",
    "statsforecast",
    "statsmodels",
    "utilsforecast",
    "xgboost",
];

macro_rules! stub_file {
    ($lib:literal, $rel:literal) => {
        BundledStubFile {
            library: $lib,
            rel_path: $rel,
            content: include_str!(concat!("../../stubs/", $rel)),
        }
    };
}

/// Embedded minimal canonical fallback stubs (PEP 561 `<pkg>-stubs` layout).
pub const BUNDLED_STUBS: &[BundledStubFile] = &[
    // Polars
    stub_file!("polars", "polars-stubs/py.typed"),
    stub_file!("polars", "polars-stubs/__init__.pyi"),
    stub_file!("polars", "polars-stubs/lazyframe/__init__.pyi"),
    stub_file!("polars", "polars-stubs/lazyframe/frame.pyi"),
    stub_file!("polars", "polars-stubs/lazyframe/group_by.pyi"),
    stub_file!("polars", "polars-stubs/dataframe/__init__.pyi"),
    stub_file!("polars", "polars-stubs/dataframe/frame.pyi"),
    stub_file!("polars", "polars-stubs/dataframe/group_by.pyi"),
    stub_file!("polars", "polars-stubs/expr/__init__.pyi"),
    stub_file!("polars", "polars-stubs/expr/expr.pyi"),
    stub_file!("polars", "polars-stubs/series/__init__.pyi"),
    stub_file!("polars", "polars-stubs/series/series.pyi"),
    stub_file!("polars", "polars-stubs/selectors.pyi"),
    // NumPy
    stub_file!("numpy", "numpy-stubs/py.typed"),
    stub_file!("numpy", "numpy-stubs/__init__.pyi"),
    stub_file!("numpy", "numpy-stubs/typing/__init__.pyi"),
    // Pandas
    stub_file!("pandas", "pandas-stubs/py.typed"),
    stub_file!("pandas", "pandas-stubs/__init__.pyi"),
    stub_file!("pandas", "pandas-stubs/core/__init__.pyi"),
    stub_file!("pandas", "pandas-stubs/core/frame.pyi"),
    stub_file!("pandas", "pandas-stubs/core/series.pyi"),
    stub_file!("pandas", "pandas-stubs/core/groupby/__init__.pyi"),
    stub_file!("pandas", "pandas-stubs/core/groupby/generic.pyi"),
    // Plotly
    stub_file!("plotly", "plotly-stubs/py.typed"),
    stub_file!("plotly", "plotly-stubs/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/_figure.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/_figurewidget.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objects/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/express/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/io/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/bar/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/barpolar/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/carpet/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/choropleth/__init__.pyi"),
    stub_file!(
        "plotly",
        "plotly-stubs/graph_objs/choroplethmap/__init__.pyi"
    ),
    stub_file!(
        "plotly",
        "plotly-stubs/graph_objs/choroplethmapbox/__init__.pyi"
    ),
    stub_file!("plotly", "plotly-stubs/graph_objs/cone/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/contour/__init__.pyi"),
    stub_file!(
        "plotly",
        "plotly-stubs/graph_objs/contourcarpet/__init__.pyi"
    ),
    stub_file!("plotly", "plotly-stubs/graph_objs/densitymap/__init__.pyi"),
    stub_file!(
        "plotly",
        "plotly-stubs/graph_objs/densitymapbox/__init__.pyi"
    ),
    stub_file!("plotly", "plotly-stubs/graph_objs/funnel/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/heatmap/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/histogram/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/histogram2d/__init__.pyi"),
    stub_file!(
        "plotly",
        "plotly-stubs/graph_objs/histogram2dcontour/__init__.pyi"
    ),
    stub_file!("plotly", "plotly-stubs/graph_objs/icicle/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/isosurface/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/layout/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/mesh3d/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/parcats/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/parcoords/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/quiver/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/scatter/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/scatter3d/__init__.pyi"),
    stub_file!(
        "plotly",
        "plotly-stubs/graph_objs/scattercarpet/__init__.pyi"
    ),
    stub_file!("plotly", "plotly-stubs/graph_objs/scattergeo/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/scattergl/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/scattermap/__init__.pyi"),
    stub_file!(
        "plotly",
        "plotly-stubs/graph_objs/scattermapbox/__init__.pyi"
    ),
    stub_file!(
        "plotly",
        "plotly-stubs/graph_objs/scatterpolar/__init__.pyi"
    ),
    stub_file!(
        "plotly",
        "plotly-stubs/graph_objs/scatterpolargl/__init__.pyi"
    ),
    stub_file!(
        "plotly",
        "plotly-stubs/graph_objs/scattersmith/__init__.pyi"
    ),
    stub_file!(
        "plotly",
        "plotly-stubs/graph_objs/scatterternary/__init__.pyi"
    ),
    stub_file!(
        "plotly",
        "plotly-stubs/graph_objs/scatterternarygl/__init__.pyi"
    ),
    stub_file!("plotly", "plotly-stubs/graph_objs/splom/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/streamtube/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/sunburst/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/surface/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/treemap/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/graph_objs/volume/__init__.pyi"),
    stub_file!("plotly", "plotly-stubs/subplots.pyi"),
    stub_file!("plotly", "plotly-stubs/tools.pyi"),
    // SciPy
    stub_file!("scipy", "scipy-stubs/py.typed"),
    stub_file!("scipy", "scipy-stubs/__init__.pyi"),
    stub_file!("scipy", "scipy-stubs/optimize.pyi"),
    stub_file!("scipy", "scipy-stubs/_lib/__init__.pyi"),
    stub_file!("scipy", "scipy-stubs/_lib/_util.pyi"),
    stub_file!("scipy", "scipy-stubs/integrate/__init__.pyi"),
    stub_file!("scipy", "scipy-stubs/integrate/_bvp.pyi"),
    stub_file!("scipy", "scipy-stubs/integrate/_ivp/__init__.pyi"),
    stub_file!("scipy", "scipy-stubs/integrate/_ivp/ivp.pyi"),
    // Statsmodels
    stub_file!("statsmodels", "statsmodels-stubs/py.typed"),
    stub_file!("statsmodels", "statsmodels-stubs/__init__.pyi"),
    stub_file!("statsmodels", "statsmodels-stubs/api.pyi"),
    stub_file!("statsmodels", "statsmodels-stubs/formula/__init__.pyi"),
    stub_file!("statsmodels", "statsmodels-stubs/formula/api.pyi"),
    stub_file!("statsmodels", "statsmodels-stubs/regression/__init__.pyi"),
    stub_file!(
        "statsmodels",
        "statsmodels-stubs/regression/linear_model.pyi"
    ),
    stub_file!("statsmodels", "statsmodels-stubs/regression/rolling.pyi"),
    stub_file!("statsmodels", "statsmodels-stubs/tsa/__init__.pyi"),
    stub_file!("statsmodels", "statsmodels-stubs/tsa/ar_model.pyi"),
    stub_file!("statsmodels", "statsmodels-stubs/tsa/stattools.pyi"),
    // Skfolio
    stub_file!("skfolio", "skfolio-stubs/py.typed"),
    stub_file!("skfolio", "skfolio-stubs/__init__.pyi"),
    stub_file!("skfolio", "skfolio-stubs/optimization/__init__.pyi"),
    stub_file!("skfolio", "skfolio-stubs/optimization/convex/__init__.pyi"),
    stub_file!("skfolio", "skfolio-stubs/prior/__init__.pyi"),
    stub_file!("skfolio", "skfolio-stubs/moments/__init__.pyi"),
    stub_file!("skfolio", "skfolio-stubs/containers/__init__.pyi"),
    stub_file!("skfolio", "skfolio-stubs/distribution/__init__.pyi"),
    stub_file!("skfolio", "skfolio-stubs/model_selection/__init__.pyi"),
    stub_file!("skfolio", "skfolio-stubs/uncertainty_set/__init__.pyi"),
    stub_file!("skfolio", "skfolio-stubs/preprocessing/__init__.pyi"),
    stub_file!("skfolio", "skfolio-stubs/portfolio/__init__.pyi"),
    stub_file!("skfolio", "skfolio-stubs/population/__init__.pyi"),
    stub_file!("skfolio", "skfolio-stubs/datasets/__init__.pyi"),
    stub_file!("skfolio", "skfolio-stubs/pre_selection/__init__.pyi"),
    stub_file!("skfolio", "skfolio-stubs/seriation/__init__.pyi"),
    stub_file!("skfolio", "skfolio-stubs/utils/__init__.pyi"),
    stub_file!("skfolio", "skfolio-stubs/utils/sorting.pyi"),
    stub_file!(
        "skfolio",
        "skfolio-stubs/optimization/hierarchical/__init__.pyi"
    ),
    stub_file!("skfolio", "skfolio-stubs/optimization/cluster/__init__.pyi"),
    stub_file!(
        "skfolio",
        "skfolio-stubs/optimization/cluster/hierarchical/__init__.pyi"
    ),
    // CVXPY
    stub_file!("cvxpy", "cvxpy-stubs/py.typed"),
    stub_file!("cvxpy", "cvxpy-stubs/__init__.pyi"),
    stub_file!("cvxpy", "cvxpy-stubs/expressions/__init__.pyi"),
    stub_file!("cvxpy", "cvxpy-stubs/expressions/expression.pyi"),
    stub_file!("cvxpy", "cvxpy-stubs/expressions/variable.pyi"),
    // LightGBM
    stub_file!("lightgbm", "lightgbm-stubs/py.typed"),
    stub_file!("lightgbm", "lightgbm-stubs/__init__.pyi"),
    stub_file!("lightgbm", "lightgbm-stubs/basic.pyi"),
    stub_file!("lightgbm", "lightgbm-stubs/sklearn.pyi"),
    stub_file!("lightgbm", "lightgbm-stubs/engine.pyi"),
    stub_file!("lightgbm", "lightgbm-stubs/callback.pyi"),
    // XGBoost
    stub_file!("xgboost", "xgboost-stubs/py.typed"),
    stub_file!("xgboost", "xgboost-stubs/__init__.pyi"),
    stub_file!("xgboost", "xgboost-stubs/core.pyi"),
    stub_file!("xgboost", "xgboost-stubs/sklearn.pyi"),
    stub_file!("xgboost", "xgboost-stubs/training.pyi"),
    stub_file!("xgboost", "xgboost-stubs/callback.pyi"),
    // CoreForecast
    stub_file!("coreforecast", "coreforecast-stubs/py.typed"),
    stub_file!("coreforecast", "coreforecast-stubs/__init__.pyi"),
    stub_file!("coreforecast", "coreforecast-stubs/grouped_array.pyi"),
    // HierarchicalForecast
    stub_file!(
        "hierarchicalforecast",
        "hierarchicalforecast-stubs/py.typed"
    ),
    stub_file!(
        "hierarchicalforecast",
        "hierarchicalforecast-stubs/__init__.pyi"
    ),
    stub_file!(
        "hierarchicalforecast",
        "hierarchicalforecast-stubs/core.pyi"
    ),
    stub_file!(
        "hierarchicalforecast",
        "hierarchicalforecast-stubs/methods.pyi"
    ),
    // MLForecast
    stub_file!("mlforecast", "mlforecast-stubs/py.typed"),
    stub_file!("mlforecast", "mlforecast-stubs/__init__.pyi"),
    stub_file!("mlforecast", "mlforecast-stubs/utils.pyi"),
    // StatsForecast
    stub_file!("statsforecast", "statsforecast-stubs/py.typed"),
    stub_file!("statsforecast", "statsforecast-stubs/__init__.pyi"),
    stub_file!("statsforecast", "statsforecast-stubs/models.pyi"),
    // UtilsForecast
    stub_file!("utilsforecast", "utilsforecast-stubs/py.typed"),
    stub_file!("utilsforecast", "utilsforecast-stubs/__init__.pyi"),
    stub_file!("utilsforecast", "utilsforecast-stubs/evaluation.pyi"),
    stub_file!("utilsforecast", "utilsforecast-stubs/losses.pyi"),
    // Scikit-learn
    stub_file!("sklearn", "sklearn-stubs/py.typed"),
    stub_file!("sklearn", "sklearn-stubs/__init__.pyi"),
    stub_file!("sklearn", "sklearn-stubs/calibration.pyi"),
    stub_file!("sklearn", "sklearn-stubs/compose/__init__.pyi"),
    stub_file!("sklearn", "sklearn-stubs/compose/_target.pyi"),
    stub_file!("sklearn", "sklearn-stubs/ensemble/__init__.pyi"),
    stub_file!("sklearn", "sklearn-stubs/ensemble/_forest.pyi"),
    stub_file!(
        "sklearn",
        "sklearn-stubs/ensemble/_hist_gradient_boosting/__init__.pyi"
    ),
    stub_file!(
        "sklearn",
        "sklearn-stubs/ensemble/_hist_gradient_boosting/gradient_boosting.pyi"
    ),
    stub_file!("sklearn", "sklearn-stubs/linear_model/__init__.pyi"),
    stub_file!("sklearn", "sklearn-stubs/linear_model/_logistic.pyi"),
    stub_file!(
        "sklearn",
        "sklearn-stubs/linear_model/_stochastic_gradient.pyi"
    ),
    stub_file!("sklearn", "sklearn-stubs/model_selection/__init__.pyi"),
    stub_file!("sklearn", "sklearn-stubs/pipeline.pyi"),
    stub_file!("sklearn", "sklearn-stubs/preprocessing/__init__.pyi"),
    stub_file!("sklearn", "sklearn-stubs/preprocessing/_data.pyi"),
    stub_file!("sklearn", "sklearn-stubs/svm/__init__.pyi"),
    stub_file!("sklearn", "sklearn-stubs/svm/_classes.pyi"),
    stub_file!("sklearn", "sklearn-stubs/tree/__init__.pyi"),
    stub_file!("sklearn", "sklearn-stubs/tree/_classes.pyi"),
];

/// Returns the platform-appropriate virtual stub root as a [`SystemPath`].
pub fn virtual_stub_root() -> &'static SystemPath {
    SystemPath::new(virtual_stub_root_for(cfg!(windows)))
}

/// Returns the virtual stub root string for the requested platform flavor.
pub const fn virtual_stub_root_for(is_windows: bool) -> &'static str {
    if is_windows {
        WINDOWS_STUB_ROOT
    } else {
        UNIX_STUB_ROOT
    }
}

/// Formats a relative POSIX stub path beneath the requested platform root.
pub fn format_virtual_stub_path(rel_posix: &str, is_windows: bool) -> String {
    let root = virtual_stub_root_for(is_windows);
    let trimmed = rel_posix.trim_start_matches('/');
    if trimmed.is_empty() {
        return root.to_string();
    }
    if is_windows {
        let mut out = String::with_capacity(root.len() + 1 + trimmed.len());
        out.push_str(root);
        out.push('\\');
        for ch in trimmed.chars() {
            out.push(if ch == '/' { '\\' } else { ch });
        }
        out
    } else {
        let mut out = String::with_capacity(root.len() + 1 + trimmed.len());
        out.push_str(root);
        out.push('/');
        out.push_str(trimmed);
        out
    }
}

/// Joins a relative POSIX stub path onto a platform-native virtual stub root.
pub fn join_virtual_stub_path(root: &SystemPath, rel_posix: &str) -> SystemPathBuf {
    let mut path = root.to_path_buf();
    for segment in rel_posix.split('/').filter(|part| !part.is_empty()) {
        path.push(segment);
    }
    path
}

pub(super) fn has_first_party_module(
    system: &dyn System,
    root: &SystemPath,
    library: &str,
) -> bool {
    let py_file = root.join(format!("{library}.py"));
    if system.is_file(&py_file) {
        return true;
    }
    let pyi_file = root.join(format!("{library}.pyi"));
    if system.is_file(&pyi_file) {
        return true;
    }
    let pkg_dir = root.join(library);
    if system.is_file(&pkg_dir.join("__init__.py")) || system.is_file(&pkg_dir.join("__init__.pyi"))
    {
        return true;
    }
    let stubs_dir = root.join(format!("{library}-stubs"));
    system.is_directory(&stubs_dir)
}

fn has_installed_typed_or_stub_package(
    system: &dyn System,
    site_packages: &SystemPath,
    library: &str,
) -> bool {
    let user_stubs_dir = site_packages.join(format!("{library}-stubs"));
    if system.is_directory(&user_stubs_dir) {
        return true;
    }
    let single_file_stub = site_packages.join(format!("{library}.pyi"));
    if system.is_file(&single_file_stub) {
        return true;
    }
    let py_typed = site_packages.join(library).join("py.typed");
    system.is_file(&py_typed)
}

/// Computes which bundled fallback stub libraries should be mounted.
///
/// A library's bundled fallback stub is mounted ONLY when:
/// - No first-party module, package, or `*-stubs` exists for that library in `src_roots` / `extra_paths`, AND
/// - No user `<pkg>-stubs` package or installed typed distribution (`py.typed`) exists in `site_packages_paths`.
pub fn select_conditional_stub_libraries(
    system: &dyn System,
    src_roots: &[SystemPathBuf],
    extra_paths: &[SystemPathBuf],
    site_packages_paths: &[SystemPathBuf],
) -> BTreeSet<&'static str> {
    let mut mounted = BTreeSet::new();
    for &library in BUNDLED_STUB_LIBRARIES {
        let shadowed_by_first_party = src_roots
            .iter()
            .chain(extra_paths.iter())
            .any(|root| has_first_party_module(system, root, library));
        if shadowed_by_first_party {
            continue;
        }
        let provided_by_env = site_packages_paths
            .iter()
            .any(|sp| has_installed_typed_or_stub_package(system, sp, library));
        if provided_by_env {
            continue;
        }
        mounted.insert(library);
    }
    mounted
}
