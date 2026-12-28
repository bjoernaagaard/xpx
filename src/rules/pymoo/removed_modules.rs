//! Modules that `pymoo` removed, by release, with the new module of each one that moved.

/// The modules that one release removed.
pub(super) struct Release {
    pub version: &'static str,
    /// Where the contents went, for an import that no single new module can serve.
    pub hint: &'static str,
    moved: &'static [Move],
    gone: &'static [&'static str],
}

/// A removed module whose `names` are all in the module `new` on pymoo 0.6.2.
pub(super) struct Move {
    old: &'static str,
    pub new: &'static str,
    names: &'static [&'static str],
    /// Names of the old module that no longer exist.
    pub dropped: Option<&'static str>,
}

impl Move {
    pub(super) fn has(&self, name: &str) -> bool {
        self.names.contains(&name)
    }
}

pub(super) fn removed_module(module: &str) -> Option<(&'static Release, Option<&'static Move>)> {
    RELEASES.iter().find_map(|release| {
        let moved = release.moved.iter().find(|entry| entry.old == module);
        (moved.is_some() || release.gone.contains(&module)).then_some((release, moved))
    })
}

const fn moved(old: &'static str, new: &'static str, names: &'static [&'static str]) -> Move {
    Move {
        old,
        new,
        names,
        dropped: None,
    }
}

const fn moved_without(
    old: &'static str,
    new: &'static str,
    names: &'static [&'static str],
    dropped: &'static str,
) -> Move {
    Move {
        old,
        new,
        names,
        dropped: Some(dropped),
    }
}

static RELEASES: &[Release] = &[
    Release {
        version: "0.5.0",
        hint: "pymoo.model became pymoo.core, the algorithms moved to pymoo.algorithms.moo and \
               pymoo.algorithms.soo.nonconvex, pymoo.performance_indicator became \
               pymoo.indicators, pymoo.decision_making became pymoo.mcdm, pymoo.configuration \
               became pymoo.config with the class Config, and the operator modules got short \
               names such as sbx, pm, rnd and lhs.",
        moved: &[
            moved(
                "pymoo.algorithms.ctaea",
                "pymoo.algorithms.moo.ctaea",
                &[
                    "CADASurvival",
                    "CTAEA",
                    "RestrictedMating",
                    "comp_by_cv_dom_then_random",
                ],
            ),
            moved(
                "pymoo.algorithms.genetic_algorithm",
                "pymoo.algorithms.base.genetic",
                &["GeneticAlgorithm"],
            ),
            moved(
                "pymoo.algorithms.moead",
                "pymoo.algorithms.moo.moead",
                &["MOEAD"],
            ),
            moved(
                "pymoo.algorithms.nsga2",
                "pymoo.algorithms.moo.nsga2",
                &["NSGA2", "RankAndCrowdingSurvival", "binary_tournament"],
            ),
            moved(
                "pymoo.algorithms.nsga3",
                "pymoo.algorithms.moo.nsga3",
                &[
                    "NSGA3",
                    "ReferenceDirectionSurvival",
                    "associate_to_niches",
                    "calc_niche_count",
                    "comp_by_cv_then_random",
                    "get_extreme_points_c",
                    "get_nadir_point",
                    "niching",
                ],
            ),
            moved(
                "pymoo.algorithms.rnsga2",
                "pymoo.algorithms.moo.rnsga2",
                &[
                    "RNSGA2",
                    "RankAndModifiedCrowdingSurvival",
                    "calc_norm_pref_distance",
                ],
            ),
            moved(
                "pymoo.algorithms.rnsga3",
                "pymoo.algorithms.moo.rnsga3",
                &[
                    "AspirationPointSurvival",
                    "RNSGA3",
                    "get_ref_dirs_from_points",
                    "line_plane_intersection",
                ],
            ),
            moved(
                "pymoo.algorithms.so_brkga",
                "pymoo.algorithms.soo.nonconvex.brkga",
                &["BRKGA", "EliteBiasedSelection", "EliteSurvival"],
            ),
            moved_without(
                "pymoo.algorithms.so_cmaes",
                "pymoo.algorithms.soo.nonconvex.cmaes",
                &["CMAES"],
                "CMAESDisplay",
            ),
            moved(
                "pymoo.algorithms.so_de",
                "pymoo.algorithms.soo.nonconvex.de",
                &["DE"],
            ),
            moved(
                "pymoo.algorithms.so_direct",
                "pymoo.algorithms.soo.nonconvex.direct",
                &["DIRECT", "norm_bounds", "update_bounds"],
            ),
            moved_without(
                "pymoo.algorithms.so_ga_niching",
                "pymoo.algorithms.soo.nonconvex.ga_niching",
                &[
                    "EpsilonClearingSurvival",
                    "NicheGA",
                    "NicheSingleObjectiveSpaceToleranceTermination",
                    "NicheTermination",
                    "comp_by_cv_and_clearing_fitness",
                ],
                "NicheDisplay",
            ),
            moved(
                "pymoo.algorithms.so_genetic_algorithm",
                "pymoo.algorithms.soo.nonconvex.ga",
                &["FitnessSurvival", "GA", "comp_by_cv_and_fitness"],
            ),
            moved(
                "pymoo.algorithms.so_local_search",
                "pymoo.algorithms.base.local",
                &["LocalSearch"],
            ),
            moved_without(
                "pymoo.algorithms.so_nelder_mead",
                "pymoo.algorithms.soo.nonconvex.nelder",
                &[
                    "NelderAndMeadTermination",
                    "NelderMead",
                    "adaptive_params",
                    "default_params",
                ],
                "NelderAndMeadTermination2",
            ),
            moved_without(
                "pymoo.algorithms.so_pattern_search",
                "pymoo.algorithms.soo.nonconvex.pattern",
                &["PatternSearch"],
                "PatternSearchDisplay or PatternSearchTermination",
            ),
            moved_without(
                "pymoo.algorithms.so_pso",
                "pymoo.algorithms.soo.nonconvex.pso",
                &[
                    "PSO",
                    "S1_exploration",
                    "S2_exploitation",
                    "S3_convergence",
                    "S4_jumping_out",
                ],
                "PSODisplay",
            ),
            moved(
                "pymoo.algorithms.so_random_search",
                "pymoo.algorithms.soo.nonconvex.random_search",
                &["RandomSearch"],
            ),
            moved(
                "pymoo.algorithms.unsga3",
                "pymoo.algorithms.moo.unsga3",
                &["UNSGA3", "comp_by_rank_and_ref_line_dist"],
            ),
            moved(
                "pymoo.decision_making.compromise_programming",
                "pymoo.mcdm.compromise_programming",
                &["CompromiseProgramming"],
            ),
            moved(
                "pymoo.decision_making.high_tradeoff",
                "pymoo.mcdm.high_tradeoff",
                &["HighTradeoffPoints"],
            ),
            moved(
                "pymoo.decision_making.pseudo_weights",
                "pymoo.mcdm.pseudo_weights",
                &["PseudoWeights"],
            ),
            moved(
                "pymoo.model.algorithm",
                "pymoo.core.algorithm",
                &["Algorithm", "filter_optimum"],
            ),
            moved("pymoo.model.callback", "pymoo.core.callback", &["Callback"]),
            moved(
                "pymoo.model.crossover",
                "pymoo.core.crossover",
                &["Crossover"],
            ),
            moved(
                "pymoo.model.decision_making",
                "pymoo.core.decision_making",
                &[
                    "DecisionMaking",
                    "NeighborFinder",
                    "find_outliers_upper_tail",
                ],
            ),
            moved(
                "pymoo.model.decomposition",
                "pymoo.core.decomposition",
                &["Decomposition"],
            ),
            moved(
                "pymoo.model.duplicate",
                "pymoo.core.duplicate",
                &[
                    "DefaultDuplicateElimination",
                    "DuplicateElimination",
                    "ElementwiseDuplicateElimination",
                    "HashDuplicateElimination",
                    "NoDuplicateElimination",
                    "default_attr",
                    "to_hash",
                ],
            ),
            moved(
                "pymoo.model.evaluator",
                "pymoo.core.evaluator",
                &["Evaluator"],
            ),
            moved(
                "pymoo.model.indicator",
                "pymoo.core.indicator",
                &["Indicator"],
            ),
            moved(
                "pymoo.model.individual",
                "pymoo.core.individual",
                &["Individual"],
            ),
            moved(
                "pymoo.model.infill",
                "pymoo.core.infill",
                &["InfillCriterion"],
            ),
            moved(
                "pymoo.model.initialization",
                "pymoo.core.initialization",
                &["Initialization"],
            ),
            moved("pymoo.model.mating", "pymoo.core.mating", &["Mating"]),
            moved("pymoo.model.mutation", "pymoo.core.mutation", &["Mutation"]),
            moved(
                "pymoo.model.plot",
                "pymoo.core.plot",
                &["Plot", "get_parameter_with_options"],
            ),
            moved(
                "pymoo.model.population",
                "pymoo.core.population",
                &[
                    "Population",
                    "interleaving_args",
                    "pop_from_array_or_individual",
                ],
            ),
            moved_without(
                "pymoo.model.problem",
                "pymoo.core.problem",
                &["Problem"],
                "ConstraintsAsPenaltyProblem or MetaProblem",
            ),
            moved(
                "pymoo.model.repair",
                "pymoo.core.repair",
                &["NoRepair", "Repair"],
            ),
            moved_without(
                "pymoo.model.replacement",
                "pymoo.core.replacement",
                &["ImprovementReplacement", "is_better"],
                "ReplacementStrategy",
            ),
            moved("pymoo.model.result", "pymoo.core.result", &["Result"]),
            moved("pymoo.model.sampling", "pymoo.core.sampling", &["Sampling"]),
            moved(
                "pymoo.model.selection",
                "pymoo.core.selection",
                &["Selection"],
            ),
            moved_without(
                "pymoo.model.survival",
                "pymoo.core.survival",
                &["Survival", "split_by_feasibility"],
                "LeastInfeasibleSurvival",
            ),
            moved(
                "pymoo.model.termination",
                "pymoo.core.termination",
                &["Termination"],
            ),
            moved(
                "pymoo.operators.crossover.edge_recombination_crossover",
                "pymoo.operators.crossover.erx",
                &[
                    "EdgeRecombinationCrossover",
                    "calc_adjency_matrix",
                    "erx",
                    "has_duplicates",
                    "letter_to_number",
                    "letters_to_numbers",
                    "number_to_letter",
                    "numbers_to_letters",
                    "remove_from_adj_list",
                ],
            ),
            moved(
                "pymoo.operators.crossover.exponential_crossover",
                "pymoo.operators.crossover.expx",
                &["ExponentialCrossover"],
            ),
            moved(
                "pymoo.operators.crossover.half_uniform_crossover",
                "pymoo.operators.crossover.hux",
                &["HalfUniformCrossover"],
            ),
            moved(
                "pymoo.operators.crossover.no_crossover",
                "pymoo.operators.crossover.nox",
                &["NoCrossover"],
            ),
            moved(
                "pymoo.operators.crossover.order_crossover",
                "pymoo.operators.crossover.ox",
                &["OrderCrossover", "ox", "random_sequence"],
            ),
            moved(
                "pymoo.operators.crossover.parent_centric_crossover",
                "pymoo.operators.crossover.pcx",
                &["PCX", "ParentCentricCrossover", "pcx"],
            ),
            moved(
                "pymoo.operators.crossover.point_crossover",
                "pymoo.operators.crossover.pntx",
                &["PointCrossover"],
            ),
            moved(
                "pymoo.operators.crossover.simulated_binary_crossover",
                "pymoo.operators.crossover.sbx",
                &["SBX", "SimulatedBinaryCrossover"],
            ),
            moved(
                "pymoo.operators.crossover.uniform_crossover",
                "pymoo.operators.crossover.ux",
                &["UniformCrossover"],
            ),
            moved(
                "pymoo.operators.mutation.inversion_mutation",
                "pymoo.operators.mutation.inversion",
                &["InversionMutation", "inversion_mutation"],
            ),
            moved(
                "pymoo.operators.mutation.no_mutation",
                "pymoo.operators.mutation.nom",
                &["NoMutation"],
            ),
            moved(
                "pymoo.operators.mutation.polynomial_mutation",
                "pymoo.operators.mutation.pm",
                &["PM", "PolynomialMutation"],
            ),
            moved(
                "pymoo.operators.sampling.latin_hypercube_sampling",
                "pymoo.operators.sampling.lhs",
                &["LatinHypercubeSampling"],
            ),
            moved(
                "pymoo.operators.sampling.random_permutation_sampling",
                "pymoo.operators.sampling.rnd",
                &["PermutationRandomSampling"],
            ),
            moved(
                "pymoo.operators.sampling.random_sampling",
                "pymoo.operators.sampling.rnd",
                &["BinaryRandomSampling", "FloatRandomSampling"],
            ),
            moved(
                "pymoo.operators.selection.random_selection",
                "pymoo.operators.selection.rnd",
                &["RandomSelection"],
            ),
            moved(
                "pymoo.operators.selection.tournament_selection",
                "pymoo.operators.selection.tournament",
                &["TournamentSelection", "compare"],
            ),
            moved(
                "pymoo.performance_indicator.distance_indicator",
                "pymoo.indicators.distance_indicator",
                &[
                    "DistanceIndicator",
                    "euclidean_distance",
                    "modified_distance",
                ],
            ),
            moved(
                "pymoo.performance_indicator.gd",
                "pymoo.indicators.gd",
                &["GD"],
            ),
            moved(
                "pymoo.performance_indicator.gd_plus",
                "pymoo.indicators.gd_plus",
                &["GDPlus"],
            ),
            moved(
                "pymoo.performance_indicator.hv",
                "pymoo.indicators.hv",
                &["Hypervolume"],
            ),
            moved(
                "pymoo.performance_indicator.igd",
                "pymoo.indicators.igd",
                &["IGD"],
            ),
            moved(
                "pymoo.performance_indicator.igd_plus",
                "pymoo.indicators.igd_plus",
                &["IGDPlus"],
            ),
            moved(
                "pymoo.performance_indicator.kktpm",
                "pymoo.indicators.kktpm",
                &["KKTPM", "solve"],
            ),
            moved(
                "pymoo.performance_indicator.rmetric",
                "pymoo.indicators.rmetric",
                &["RMetric"],
            ),
        ],
        gone: &[
            "pymoo.algorithms.so_aco",
            "pymoo.algorithms.so_adam",
            "pymoo.algorithms.so_gradient_descent",
            "pymoo.algorithms.so_sqlp",
            "pymoo.configuration",
            "pymoo.decision_making",
            "pymoo.decision_making.high_tradeoff_inverted",
            "pymoo.model",
            "pymoo.operators.crossover.biased_crossover",
            "pymoo.operators.crossover.differental_evolution_crossover",
            "pymoo.operators.crossover.nelder_mead_crossover",
            "pymoo.operators.ensemble_mating",
            "pymoo.operators.mutation.bitflip_mutation",
            "pymoo.operators.survival.age",
            "pymoo.performance_indicator",
            "pymoo.problems.gradient",
            "pymoo.util.approx_grad",
            "pymoo.util.mathematics",
            "pymoo.util.subset_max_energy",
        ],
    },
    Release {
        version: "0.6.0",
        hint: "The termination classes are in pymoo.termination under new names, \
               pymoo.core.mixed and the variable types of pymoo.core.variable replace the mixed \
               variable operators, an operator takes vtype=float and repair=RoundingRepair() in \
               place of the integer wrappers, and the problem wrappers are in pymoo.constraints \
               and pymoo.gradient.",
        moved: &[
            moved(
                "pymoo.algorithms.soo.nonconvex.nelder_mead",
                "pymoo.algorithms.soo.nonconvex.nelder",
                &[
                    "NelderAndMeadTermination",
                    "NelderMead",
                    "adaptive_params",
                    "default_params",
                ],
            ),
            moved_without(
                "pymoo.algorithms.soo.nonconvex.pattern_search",
                "pymoo.algorithms.soo.nonconvex.pattern",
                &["PatternSearch", "calc_sign"],
                "PatternSearchDisplay",
            ),
            moved(
                "pymoo.operators.crossover.util",
                "pymoo.util.misc",
                &["crossover_mask", "row_at_least_once_true"],
            ),
            moved(
                "pymoo.problems.autodiff",
                "pymoo.gradient.automatic",
                &["AutomaticDifferentiation"],
            ),
            moved(
                "pymoo.problems.constr_as_penalty",
                "pymoo.constraints.as_penalty",
                &["ConstraintsAsPenalty"],
            ),
            moved(
                "pymoo.util.termination.collection",
                "pymoo.termination.collection",
                &["TerminationCollection"],
            ),
            moved(
                "pymoo.util.termination.max_eval",
                "pymoo.termination.max_eval",
                &["MaximumFunctionCallTermination"],
            ),
            moved(
                "pymoo.util.termination.max_gen",
                "pymoo.termination.max_gen",
                &["MaximumGenerationTermination"],
            ),
            moved(
                "pymoo.util.termination.max_time",
                "pymoo.termination.max_time",
                &["TimeBasedTermination"],
            ),
            moved(
                "pymoo.util.termination.no_termination",
                "pymoo.core.termination",
                &["NoTermination"],
            ),
        ],
        gone: &[
            "pymoo.interface",
            "pymoo.operators.integer_from_float_operator",
            "pymoo.operators.mixed_variable_operator",
            "pymoo.problems.bounds_as_constr",
            "pymoo.problems.cv_as_obj",
            "pymoo.problems.meta",
            "pymoo.problems.stun",
            "pymoo.util.termination",
            "pymoo.util.termination.constr_violation",
            "pymoo.util.termination.default",
            "pymoo.util.termination.f_tol",
            "pymoo.util.termination.f_tol_single",
            "pymoo.util.termination.min_igd",
            "pymoo.util.termination.sliding_window_termination",
            "pymoo.util.termination.x_tol",
        ],
    },
    Release {
        version: "0.6.1.6",
        hint: "The compiled functions and is_compiled are in pymoo.functions, and the plotting \
               helpers are in pymoo.visualization.util.",
        moved: &[
            moved(
                "pymoo.util.function_loader",
                "pymoo.functions",
                &[
                    "FunctionLoader",
                    "get_functions",
                    "is_compiled",
                    "load_function",
                ],
            ),
            moved(
                "pymoo.util.mnn",
                "pymoo.functions.standard.mnn",
                &["calc_2nn", "calc_mnn", "calc_mnn_base"],
            ),
            moved(
                "pymoo.util.plotting",
                "pymoo.visualization.util",
                &[
                    "animate",
                    "plot",
                    "plot_2d",
                    "plot_3d",
                    "plot_problem_surface",
                ],
            ),
            moved(
                "pymoo.util.pruning_cd",
                "pymoo.functions.standard.pruning_cd",
                &["calc_pcd"],
            ),
            moved(
                "pymoo.util.stochastic_ranking",
                "pymoo.functions.standard.stochastic_ranking",
                &["stochastic_ranking"],
            ),
        ],
        gone: &[
            "pymoo.algorithms.soo.univariate.backtracking",
            "pymoo.indicators.hv.monte_carlo",
        ],
    },
    Release {
        version: "0.6.2",
        hint: "NonDominatedSorting and find_non_dominated are in \
               pymoo.util.nds.non_dominated_sorting, and the hypervolume is computed by the \
               moocore package.",
        moved: &[
            moved(
                "pymoo.util.nds.dominance_degree_non_dominated_sort",
                "pymoo.functions.standard.non_dominated_sorting",
                &[
                    "construct_comp_matrix",
                    "construct_domination_matrix",
                    "dda_ens",
                    "dda_ns",
                    "dominance_degree_non_dominated_sort",
                ],
            ),
            moved(
                "pymoo.util.nds.efficient_non_dominated_sort",
                "pymoo.functions.standard.non_dominated_sorting",
                &[
                    "binary_search",
                    "efficient_non_dominated_sort",
                    "sequential_search",
                ],
            ),
            moved(
                "pymoo.util.nds.find_non_dominated",
                "pymoo.util.nds.non_dominated_sorting",
                &["find_non_dominated"],
            ),
            moved(
                "pymoo.util.nds.tree_based_non_dominated_sort",
                "pymoo.functions.standard.non_dominated_sorting",
                &[
                    "Tree",
                    "check_tree",
                    "tree_based_non_dominated_sort",
                    "update_tree",
                ],
            ),
        ],
        gone: &[
            "pymoo.functions.standard.hv",
            "pymoo.indicators.hv.exact",
            "pymoo.indicators.hv.exact_2d",
            "pymoo.util.hv",
            "pymoo.util.nds.naive_non_dominated_sort",
        ],
    },
];
