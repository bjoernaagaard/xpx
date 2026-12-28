//! Names that `pymoo` removed from modules that still exist, with the new home of each one.

/// A name that `module` no longer has.
#[derive(Clone, Copy)]
pub(super) struct RemovedName {
    pub since: &'static str,
    pub change: Change,
}

#[derive(Clone, Copy)]
pub(super) enum Change {
    /// The module that holds the name on pymoo 0.6.2.
    Moved(&'static str),
    /// What replaces the name, if anything does.
    Gone(Option<&'static str>),
}

const fn moved(since: &'static str, module: &'static str) -> RemovedName {
    RemovedName {
        since,
        change: Change::Moved(module),
    }
}

const fn replaced(since: &'static str, hint: &'static str) -> RemovedName {
    RemovedName {
        since,
        change: Change::Gone(Some(hint)),
    }
}

const fn gone(since: &'static str) -> RemovedName {
    RemovedName {
        since,
        change: Change::Gone(None),
    }
}

pub(super) fn removed_name(module: &str, name: &str) -> Option<RemovedName> {
    REMOVED_NAMES
        .iter()
        .find(|(owner, names, _)| *owner == module && names.contains(&name))
        .map(|(_, _, removed)| *removed)
}

/// Each module, the names that it lost together, and what became of them.
static REMOVED_NAMES: &[(&str, &[&str], RemovedName)] = &[
    (
        "pymoo.algorithms.moo.nsga2",
        &["calc_crowding_distance"],
        moved(
            "0.6.1",
            "pymoo.operators.survival.rank_and_crowding.metrics",
        ),
    ),
    (
        "pymoo.algorithms.soo.nonconvex.cmaes",
        &["CMAESDisplay"],
        gone("0.6.0"),
    ),
    (
        "pymoo.algorithms.soo.nonconvex.de",
        &["DES"],
        moved("0.6.0", "pymoo.operators.selection.des"),
    ),
    (
        "pymoo.algorithms.soo.nonconvex.ga_niching",
        &["NicheDisplay"],
        gone("0.6.0"),
    ),
    (
        "pymoo.algorithms.soo.nonconvex.pso",
        &["PSODisplay"],
        gone("0.6.0"),
    ),
    (
        "pymoo.algorithms.soo.nonconvex.pso",
        &["PSOAnimation"],
        moved("0.6.1.6", "pymoo.visualization.app.pso"),
    ),
    (
        "pymoo.core.crossover",
        &["ElementwiseCrossover"],
        gone("0.6.0"),
    ),
    (
        "pymoo.core.evaluator",
        &["set_cv", "set_feasibility"],
        gone("0.6.0"),
    ),
    (
        "pymoo.core.problem",
        &[
            "calc_constr",
            "calc_pf",
            "calc_ps",
            "check",
            "default_return_values",
            "dict_with_none",
            "elementwise_eval",
            "looped_eval",
            "out_to_1d_ndarray",
            "out_to_2d_ndarray",
            "out_to_float",
            "out_to_ndarray",
            "replace_nan_values",
        ],
        gone("0.6.0"),
    ),
    (
        "pymoo.core.problem",
        &["dask_parallelized_eval"],
        replaced(
            "0.6.0",
            "Give the problem elementwise_runner=DaskParallelization(client), with \
             DaskParallelization from pymoo.parallelization.",
        ),
    ),
    (
        "pymoo.core.problem",
        &["starmap_parallelized_eval"],
        replaced(
            "0.6.0",
            "Give the problem elementwise_runner=StarmapParallelization(pool.starmap), with \
             StarmapParallelization from pymoo.parallelization.",
        ),
    ),
    (
        "pymoo.core.problem",
        &["DaskParallelization"],
        moved("0.6.1.6", "pymoo.parallelization.dask"),
    ),
    (
        "pymoo.core.problem",
        &["JoblibParallelization"],
        moved("0.6.1.6", "pymoo.parallelization.joblib"),
    ),
    (
        "pymoo.core.problem",
        &["RayParallelization"],
        moved("0.6.1.6", "pymoo.parallelization.ray"),
    ),
    ("pymoo.core.survival", &["calc_adapt_eps"], gone("0.6.0")),
    (
        "pymoo.gradient",
        &["GRADIENT_MODULE", "TOOLBOX"],
        gone("0.6.1.6"),
    ),
    (
        "pymoo.indicators.hv",
        &["hypervolume_by_command"],
        gone("0.6.0"),
    ),
    ("pymoo.indicators.hv", &["hvc_looped"], gone("0.6.2")),
    (
        "pymoo.indicators.hv.approximate",
        &["alpha", "hv_monte_carlo", "hvc_monte_carlo"],
        gone("0.6.2"),
    ),
    (
        "pymoo.operators.crossover.pcx",
        &["eps_if_less_than_eps"],
        gone("0.6.0"),
    ),
    (
        "pymoo.operators.mutation.bitflip",
        &["BinaryBitflipMutation"],
        replaced("0.6.0", "Use BitflipMutation from the same module."),
    ),
    (
        "pymoo.operators.sampling.rnd",
        &["random_by_bounds"],
        gone("0.6.1"),
    ),
    (
        "pymoo.optimize",
        &["default_termination"],
        moved("0.6.0", "pymoo.core.algorithm"),
    ),
    (
        "pymoo.problems.single.multimodal",
        &["curve"],
        gone("0.6.0"),
    ),
    (
        "pymoo.util.display",
        &["Output", "pareto_front_if_possible"],
        moved("0.6.0", "pymoo.util.display.output"),
    ),
    (
        "pymoo.util.display",
        &["MultiObjectiveDisplay"],
        replaced(
            "0.6.0",
            "Subclass MultiObjectiveOutput from pymoo.util.display.multi, and give it to the \
             algorithm as output=.",
        ),
    ),
    (
        "pymoo.util.display",
        &["Display"],
        replaced(
            "0.6.0",
            "Subclass Output from pymoo.util.display.output, and give it to the algorithm as \
             output=.",
        ),
    ),
    (
        "pymoo.util.display",
        &["SingleObjectiveDisplay"],
        replaced(
            "0.6.0",
            "Subclass SingleObjectiveOutput from pymoo.util.display.single, and give it to \
             the algorithm as output=.",
        ),
    ),
    (
        "pymoo.util.misc",
        &["norm_euclidean_distance"],
        gone("0.5.0"),
    ),
    (
        "pymoo.util.misc",
        &["euclidean_distance"],
        moved("0.5.0", "pymoo.indicators.distance_indicator"),
    ),
    ("pymoo.util.misc", &["random_permuations"], gone("0.6.1.5")),
    (
        "pymoo.util.misc",
        &["calc_perpendicular_distance"],
        moved(
            "0.6.1.6",
            "pymoo.functions.standard.calc_perpendicular_distance",
        ),
    ),
];

/// The new module of a `pymoo.factory` function that still exists.
pub(super) fn factory_home(name: &str) -> Option<&'static str> {
    match name {
        "get_problem" => Some("pymoo.problems"),
        "get_termination" => Some("pymoo.termination"),
        "get_reference_directions" => Some("pymoo.util.ref_dirs"),
        _ => None,
    }
}

/// How to do without a `pymoo.factory` function that built an object from its name.
pub(super) fn factory_replacement(name: &str) -> Option<&'static str> {
    match name {
        "get_sampling" => Some(
            "get_sampling raises since pymoo 0.6.0, and pymoo.factory is gone since 0.6.1. \
             Build the class. FloatRandomSampling, BinaryRandomSampling, \
             IntegerRandomSampling and PermutationRandomSampling are in \
             pymoo.operators.sampling.rnd, and LHS is in pymoo.operators.sampling.lhs.",
        ),
        "get_crossover" => Some(
            "get_crossover raises since pymoo 0.6.0, and pymoo.factory is gone since 0.6.1. \
             Build the class, each from its module in pymoo.operators.crossover. SBX is in \
             sbx, DEX in dex, PCX in pcx, UniformCrossover in ux, HalfUniformCrossover in \
             hux, ExponentialCrossover in expx, SinglePointCrossover, TwoPointCrossover and \
             PointCrossover in pntx, OrderCrossover in ox, and EdgeRecombinationCrossover in \
             erx. For integers, give SBX vtype=float and repair=RoundingRepair().",
        ),
        "get_mutation" => Some(
            "get_mutation raises since pymoo 0.6.0, and pymoo.factory is gone since 0.6.1. \
             Build the class, each from its module in pymoo.operators.mutation. PM is in pm, \
             BitflipMutation in bitflip, InversionMutation in inversion, and NoMutation in \
             nom. For integers, give PM vtype=float and repair=RoundingRepair(). The chance \
             per variable is now prob_var, and prob is the share of individuals that mutate.",
        ),
        "get_selection" => Some(
            "get_selection raises since pymoo 0.6.0, and pymoo.factory is gone since 0.6.1. \
             Use RandomSelection from pymoo.operators.selection.rnd or TournamentSelection \
             from pymoo.operators.selection.tournament.",
        ),
        "get_algorithm" => Some(
            "get_algorithm raises since pymoo 0.6.0, and pymoo.factory is gone since 0.6.1. \
             Import the class, such as NSGA2 from pymoo.algorithms.moo.nsga2 or GA from \
             pymoo.algorithms.soo.nonconvex.ga, and call it with the same keywords.",
        ),
        "get_performance_indicator" => Some(
            "get_performance_indicator raises since pymoo 0.6.0, and pymoo.factory is gone \
             since 0.6.1. Build the class and call the object, as in HV(ref_point=point)(F). \
             GD is in pymoo.indicators.gd, GDPlus in gd_plus, IGD in igd, IGDPlus in \
             igd_plus, and HV in hv.",
        ),
        "get_decision_making" => Some(
            "get_decision_making raises since pymoo 0.6.0, and pymoo.factory is gone since \
             0.6.1. Use PseudoWeights from pymoo.mcdm.pseudo_weights or HighTradeoffPoints \
             from pymoo.mcdm.high_tradeoff.",
        ),
        "get_decomposition" => Some(
            "get_decomposition is gone since pymoo 0.6.0, and the import raises. Build the \
             class, each from its module in pymoo.decomposition. ASF is in asf, AASF in aasf, \
             PBI in pbi, Tchebicheff in tchebicheff, WeightedSum in weighted_sum, and \
             PerpendicularDistance in perp_dist.",
        ),
        "get_visualization" => Some(
            "get_visualization raises since pymoo 0.6.0, and pymoo.factory is gone since \
             0.6.1. Build the class, each from its module in pymoo.visualization. Scatter is \
             in scatter, Heatmap in heatmap, PCP in pcp, Petal in petal, Radar in radar, \
             Radviz in radviz, StarCoordinate in star_coordinate, and FitnessLandscape in \
             fitness_landscape.",
        ),
        _ => None,
    }
}
