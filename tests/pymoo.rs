use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::{RuleSet, Severity};

fn removed(source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&["pymoo/removed-in-pymoo".into()], &[])
        .expect("removed-in-pymoo must be registered");
    let result = xpx::check_source(source, Path::new("sample.py"), &rules);
    assert!(result.syntax_error.is_none(), "{source}");
    assert!(
        result
            .diagnostics
            .iter()
            .all(|d| d.severity == Severity::Error
                && d.fix.as_ref().is_none_or(|f| f.applicability().is_unsafe()))
    );
    result.diagnostics
}

fn marked(source: &str) -> Vec<&str> {
    removed(source).iter().map(|d| &source[d.range]).collect()
}

fn fixed(source: &str) -> String {
    let diagnostics = removed(source);
    assert_eq!(apply_fixes(source, &diagnostics, false).1, 0);
    apply_fixes(source, &diagnostics, true).0
}

#[test]
fn removed_in_pymoo_example() {
    let before = "\
from pymoo.factory import get_problem, get_sampling, get_crossover, get_mutation
from pymoo.algorithms.nsga2 import NSGA2
from pymoo.performance_indicator.hv import Hypervolume
from pymoo.optimize import minimize

algorithm = NSGA2(pop_size=100, sampling=get_sampling('real_random'))
res = minimize(get_problem('zdt1'), algorithm, ('f_tol', 0.0025), seed=1)
hv = Hypervolume(ref_point=np.array([1.1, 1.1])).calc(res.F)
";
    assert_eq!(
        marked(before),
        [
            "get_problem",
            "get_sampling",
            "get_crossover",
            "get_mutation",
            "pymoo.algorithms.nsga2",
            "pymoo.performance_indicator.hv",
            "'f_tol'",
            "Hypervolume(ref_point=np.array([1.1, 1.1])).calc(res.F)",
        ]
    );
    let after = "\
from pymoo.problems import get_problem
from pymoo.factory import get_sampling, get_crossover, get_mutation
from pymoo.algorithms.moo.nsga2 import NSGA2
from pymoo.indicators.hv import Hypervolume
from pymoo.optimize import minimize

algorithm = NSGA2(pop_size=100, sampling=get_sampling('real_random'))
res = minimize(get_problem('zdt1'), algorithm, ('f_tol', 0.0025), seed=1)
hv = Hypervolume(ref_point=np.array([1.1, 1.1])).do(res.F)
";
    assert_eq!(fixed(before), after);
}

#[test]
fn removed_in_pymoo_import_fixes() {
    for (before, after, reports) in [
        (
            "from pymoo.factory import get_termination",
            "from pymoo.termination import get_termination",
            1,
        ),
        (
            "from pymoo.factory import get_problem as p",
            "from pymoo.problems import get_problem as p",
            1,
        ),
        (
            "from pymoo.factory import (\n    get_problem,\n    get_reference_directions as dirs,\n)",
            "from pymoo.problems import get_problem\nfrom pymoo.util.ref_dirs import get_reference_directions as dirs",
            2,
        ),
        (
            "from pymoo.model.duplicate import to_hash as h, default_attr",
            "from pymoo.core.duplicate import to_hash as h, default_attr",
            1,
        ),
        (
            "from pymoo.algorithms.so_nelder_mead import NelderMead",
            "from pymoo.algorithms.soo.nonconvex.nelder import NelderMead",
            1,
        ),
        (
            "from pymoo.util.display import Output, pareto_front_if_possible as front",
            "from pymoo.util.display.output import Output, pareto_front_if_possible as front",
            1,
        ),
        (
            "from pymoo.util.display import (\n    Output,  # text\n    pareto_front_if_possible,\n)",
            "from pymoo.util.display.output import (\n    Output,  # text\n    pareto_front_if_possible,\n)",
            2,
        ),
        (
            "from pymoo.core.problem import Problem, DaskParallelization, RayParallelization as Ray, check",
            "from pymoo.core.problem import Problem, check\nfrom pymoo.parallelization.dask import DaskParallelization\nfrom pymoo.parallelization.ray import RayParallelization as Ray",
            3,
        ),
        (
            "def f():\n    from pymoo.util.misc import cdist, euclidean_distance\n    return 1",
            "def f():\n    from pymoo.util.misc import cdist\n    from pymoo.indicators.distance_indicator import euclidean_distance\n    return 1",
            1,
        ),
        (
            "x = 1; from pymoo.optimize import minimize, default_termination",
            "x = 1; from pymoo.optimize import minimize; from pymoo.core.algorithm import default_termination",
            1,
        ),
        (
            "if x: from pymoo.optimize import minimize, default_termination",
            "if x: from pymoo.optimize import minimize; from pymoo.core.algorithm import default_termination",
            1,
        ),
    ] {
        assert_eq!(removed(before).len(), reports, "{before}");
        let result = fixed(before);
        assert_eq!(result, after);
        assert!(removed(&result).iter().all(|d| d.fix.is_none()), "{result}");
    }
}

#[test]
fn removed_in_pymoo_imports_without_a_fix() {
    for (source, spans) in [
        ("import pymoo.factory as f", vec!["pymoo.factory"]),
        ("from pymoo.factory import *", vec!["*"]),
        (
            "from pymoo.factory import get_crossover_options",
            vec!["get_crossover_options"],
        ),
        (
            "import numpy, pymoo.model.problem as p, pymoo.util.hv",
            vec!["pymoo.model.problem", "pymoo.util.hv"],
        ),
        (
            "from pymoo.model.problem import Problem, MetaProblem",
            vec!["pymoo.model.problem"],
        ),
        (
            "from pymoo.model.problem import *",
            vec!["pymoo.model.problem"],
        ),
        ("from pymoo.model import problem", vec!["pymoo.model"]),
        (
            "from pymoo.util.function_loader import other",
            vec!["pymoo.util.function_loader"],
        ),
        (
            "from pymoo.util.display import Display, MultiObjectiveDisplay",
            vec!["Display", "MultiObjectiveDisplay"],
        ),
        ("from pymoo.gradient import TOOLBOX as t", vec!["TOOLBOX"]),
        // The comment and the shared bound name would not survive a split.
        (
            "from pymoo.optimize import (\n    minimize,  # run\n    default_termination,\n)",
            vec!["default_termination"],
        ),
        (
            "from pymoo.optimize import minimize as m, default_termination as m",
            vec!["default_termination"],
        ),
    ] {
        assert_eq!(marked(source), spans, "{source}");
        assert!(removed(source).iter().all(|d| d.fix.is_none()), "{source}");
    }
}

#[test]
fn removed_in_pymoo_skips_supported_and_compat_code() {
    for source in [
        "from pymoo.core.problem import Problem",
        "from pymoo.core.problem import *",
        "from .pymoo.factory import get_problem\nimport pymoo",
        "from pymoo import factory",
        "try:\n    from pymoo.factory import get_problem\nexcept ImportError:\n    pass",
        "try:\n    pass\nexcept:\n    import pymoo.model",
        "if pymoo_version < (0, 6):\n    from pymoo.factory import get_problem",
        "if pymoo.__version__ < '0.6':\n    pass\nelse:\n    from pymoo.optimize import default_termination",
        "from pymoo.indicators.hv import HV\nwith pytest.raises(AttributeError):\n    HV(p).calc(F)",
    ] {
        assert_eq!(marked(source), Vec::<&str>::new(), "{source}");
    }
    for source in [
        "try:\n    from pymoo.factory import get_problem\nexcept KeyError:\n    pass",
        "with open(p):\n    from pymoo.factory import get_problem",
    ] {
        assert_eq!(removed(source).len(), 1, "{source}");
    }
}

#[test]
fn removed_in_pymoo_termination_names() {
    let imports = "\
import pymoo.termination
from pymoo.termination import get_termination
from pymoo.optimize import minimize
";
    for (call, name) in [
        ("get_termination('default_multi')", Some("'default_multi'")),
        ("get_termination(\"igd\", 1)", Some("\"igd\"")),
        ("pymoo.termination.get_termination('xtol')", Some("'xtol'")),
        ("minimize(p, a, ('ftol_s', 1))", Some("'ftol_s'")),
        (
            "minimize(p, a, termination=('default_single',))",
            Some("'default_single'"),
        ),
        ("get_termination('n_gen', 'f_tol')", None),
        ("get_termination('moo')", None),
        ("minimize(p, a, ('n_gen', 5))", None),
        ("minimize(p, a, seed=('f_tol', 1))", None),
        ("other.get_termination('f_tol')", None),
        ("print(('f_tol', 1))", None),
    ] {
        let source = format!("{imports}{call}\n");
        assert_eq!(marked(&source), Vec::from_iter(name), "{call}");
    }
    let scipy = "\
import pymoo
from scipy.optimize import minimize
minimize(f, x, ('f_tol', 1))
";
    assert!(removed(scipy).is_empty());
}

#[test]
fn removed_in_pymoo_indicator_calc() {
    let source = "\
import pymoo.indicators.igd as igd
from pymoo.indicators.hv import HV
from pymoo.performance_indicator.rmetric import Other

ind = HV(ref_point=p)
ind.calc(F, x=1)
igd.IGD(pf).calc(
    F
)

mixed = HV(p)
mixed = Price()
mixed.calc(F)
Other(p).calc(F)
unknown.calc(F)

def local(ind):
    return ind.calc(F)
";
    let imports = ["pymoo.performance_indicator.rmetric"];
    assert_eq!(
        marked(source),
        [
            imports[0],
            "ind.calc(F, x=1)",
            "igd.IGD(pf).calc(\n    F\n)"
        ]
    );
    assert_eq!(
        removed(source)[1].message,
        "An indicator has no calc since pymoo 0.5.0, and the call raises AttributeError. Write \
         ind.do(F, x=1). From pymoo 0.6.0 on the object can also be called, as in ind(F, x=1)."
    );
    assert_eq!(
        fixed(source),
        source
            .replace("ind.calc(F, x=1)", "ind.do(F, x=1)")
            .replace("(pf).calc(", "(pf).do(")
    );

    let shadowed = "\
from pymoo.indicators.hv import HV
class HV:
    pass
HV(p).calc(F)
";
    assert!(removed(shadowed).is_empty());
}

fn check(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[format!("pymoo/{rule}")], &[])
        .expect("the rule must be registered");
    let result = xpx::check_source(source, Path::new("sample.py"), &rules);
    assert!(result.syntax_error.is_none(), "{source}");
    result.diagnostics
}

fn spans<'a>(rule: &str, source: &'a str) -> Vec<&'a str> {
    check(rule, source)
        .iter()
        .map(|d| &source[d.range])
        .collect()
}

/// Apply the fixes once, and check that they are unsafe and leave valid Python.
fn fix(rule: &str, source: &str) -> String {
    let diagnostics = check(rule, source);
    assert_eq!(apply_fixes(source, &diagnostics, false).1, 0, "{source}");
    let result = apply_fixes(source, &diagnostics, true).0;
    check(rule, &result);
    result
}

#[track_caller]
fn assert_silent(rule: &str, sources: &[String]) {
    for source in sources {
        assert_eq!(spans(rule, source), Vec::<&str>::new(), "{source}");
    }
}

const RUN: &str = "\
from pymoo.optimize import minimize
algorithm = NSGA2(pop_size=100, callback=Best())
res = minimize(problem, algorithm, ('n_gen', 200), seed=1)
";

#[test]
fn algorithm_read_after_minimize_reads_the_result() {
    let rule = "algorithm-read-after-minimize";
    for (read, span, after) in [
        (
            "best = algorithm.callback.data['best']",
            "algorithm.callback",
            "best = res.algorithm.callback.data['best']",
        ),
        (
            "if done:\n    print(algorithm.result())",
            "algorithm.result",
            "if done:\n    print(res.algorithm.result())",
        ),
        (
            "algorithm.n_gen += 1",
            "algorithm.n_gen",
            "res.algorithm.n_gen += 1",
        ),
        (
            "[algorithm.pop for _ in x]",
            "algorithm.pop",
            "[res.algorithm.pop for _ in x]",
        ),
    ] {
        let source = format!("{RUN}{read}\n");
        assert_eq!(spans(rule, &source), [span], "{read}");
        assert_eq!(fix(rule, &source), format!("{RUN}{after}\n"));
    }
    let annotated = RUN.replace("res =", "res: Result =");
    assert_eq!(spans(rule, &format!("{annotated}algorithm.opt\n")).len(), 1);
    let second = format!("{RUN}last = minimize(other, algorithm)\nalgorithm.opt\n");
    assert!(fix(rule, &second).ends_with("\nlast.algorithm.opt\n"));
}

#[test]
fn algorithm_read_after_minimize_skips_other_objects() {
    let rule = "algorithm-read-after-minimize";
    let mut sources: Vec<String> = [
        "algorithm.pop_size",
        "algorithm.pop = None",
        "def f():\n    return algorithm.pop",
        "f = lambda: algorithm.pop",
        "algorithm = NSGA2()\nalgorithm.pop",
        "[algorithm.pop for algorithm in runs]",
        "for algorithm in runs:\n    algorithm.pop",
        "for run in runs:\n    algorithm.pop\n    algorithm = run",
        "(algorithm := res.algorithm).pop\nalgorithm.pop",
        "algorithm.pop\nalgorithm.next()",
    ]
    .iter()
    .map(|read| format!("{RUN}{read}\n"))
    .collect();
    for (old, new) in [
        ("seed=1", "copy_algorithm=False"),
        ("seed=1", "**options"),
        ("pymoo.optimize", "scipy.optimize"),
        // The name then holds the result, which has the same attributes.
        ("res =", "algorithm ="),
    ] {
        let run = RUN.replace(old, new);
        sources.push(format!("import pymoo\n{run}algorithm.pop\n"));
    }
    sources.push(format!("algorithm.pop\n{RUN}"));
    assert_silent(rule, &sources);
}

fn problem(base: &str, init: &str, body: &str) -> String {
    format!(
        "\
from pymoo.core.problem import ElementwiseProblem, Problem

class Bounded({base}):
    def __init__(self, **kwargs):
        {init}

    def _evaluate(self, x, out, *args, **kwargs):
        {body}
"
    )
}

#[test]
fn constraint_not_declared_reports_each_count() {
    let rule = "constraint-not-declared";
    let init = "super().__init__(n_var=2, n_obj=1, xl=0.0, xu=1.0)";
    let source = problem("Problem", init, "out['G'] = out[\"H\"] = x[:, 0]");
    assert_eq!(spans(rule, &source), ["out['G']", "out[\"H\"]"]);
    let diagnostics = check(rule, &source);
    assert!(diagnostics.iter().all(|d| d.fix.is_none()));
    assert!(diagnostics[0].message.contains("never passes n_ieq_constr"));
    assert!(diagnostics[1].message.contains("never passes n_eq_constr"));

    let declared = "super().__init__(n_var=2, n_ieq_constr=1)";
    let both = "out['G'] = 1; out['H'] = 2";
    let source = problem("ElementwiseProblem", declared, both);
    assert_eq!(spans(rule, &source), ["out['H']"]);
}

#[test]
fn constraint_not_declared_needs_a_visible_init() {
    let write = "out['G'] = 0.5 - x[:, 0]";
    let mut sources: Vec<String> = [
        "super().__init__(n_var=2, n_constr=1)",
        "super().__init__(2, n_obj=1)",
        "super().__init__(n_var=2, **kwargs)",
        "super().__init__()",
        "super().__init__(n_var=2); self.n_ieq_constr = 1",
        "pass",
    ]
    .iter()
    .map(|init| problem("Problem", init, write))
    .collect();
    let init = "super().__init__(n_var=2)";
    sources.push(problem("Other", init, write));
    sources.push(problem("Problem", init, "y = out['G']; out['F'] = y"));
    assert_silent("constraint-not-declared", &sources);
}

#[test]
fn decision_weights_example() {
    let imports = "\
import numpy as np
from pymoo.decomposition.asf import ASF
from pymoo.mcdm.pseudo_weights import PseudoWeights
";
    let rule = "decision-weights";
    let source = format!(
        "{imports}i = ASF().do(F, np.array([0.2, 0.8])).argmin()\nj = PseudoWeights(np.array([2, 8])).do(F)\n"
    );
    assert_eq!(
        spans(rule, &source),
        ["ASF().do(F, np.array([0.2, 0.8]))", "2", "8"]
    );
    assert_eq!(
        fix(rule, &source),
        source.replace("F, np.array", "F, 1 / np.array")
    );
    for (call, expected) in [
        ("PseudoWeights([1.5, 1, 1.0, 0.5, -2, w])", vec!["1.5"]),
        (
            "PseudoWeights(np.asarray([20.0, 80.0]))",
            vec!["20.0", "80.0"],
        ),
        ("PseudoWeights((2, 8))", vec![]),
        ("PseudoWeights(np.zeros([2, 8]))", vec![]),
        ("ASF(eps=1).do(F, np.array([0.5, 0.5, 0.5]))", vec![]),
        ("ASF().do(F, np.array([1, 2]))", vec![]),
        ("ASF().do(F, 1 / np.array([0.2, 0.8]))", vec![]),
        ("ASF().do(F, np.array([0.2, 0.8]), eps=1)", vec![]),
        ("Other().do(F, np.array([0.2, 0.8]))", vec![]),
    ] {
        let source = format!("{imports}{call}\n");
        assert_eq!(spans(rule, &source), expected, "{call}");
    }
}

#[test]
fn deprecated_in_pymoo_moves_the_runner_import() {
    let rule = "deprecated-in-pymoo";
    let name = "StarmapParallelization";
    for (before, span, after) in [
        (
            "from pymoo.core.problem import (StarmapParallelization,)",
            "from pymoo.core.problem import (StarmapParallelization,)",
            "from pymoo.parallelization import (StarmapParallelization,)",
        ),
        (
            "from pymoo.core.problem import StarmapParallelization as S",
            name,
            "from pymoo.parallelization import StarmapParallelization as S",
        ),
        (
            "from pymoo.core.problem import Problem, StarmapParallelization as S",
            name,
            "from pymoo.core.problem import Problem\nfrom pymoo.parallelization import StarmapParallelization as S",
        ),
        (
            "from pymoo.core.problem import (\n    StarmapParallelization,  # runner\n)",
            name,
            "from pymoo.parallelization import (\n    StarmapParallelization,  # runner\n)",
        ),
    ] {
        assert_eq!(spans(rule, before), [span], "{before}");
        assert_eq!(fix(rule, before), after);
    }
    let import = "from pymoo.core.problem import StarmapParallelization";
    let handled = |error: &str| format!("try:\n    {import}\nexcept {error}:\n    pass\n");
    assert_eq!(spans(rule, &handled("ValueError")), [import]);
    assert_silent(
        rule,
        &[
            handled("ImportError"),
            format!("with pytest.warns(DeprecationWarning):\n    {import}\n"),
            format!("if pymoo.__version__ < '0.6.1.6':\n    {import}\n"),
            "from pymoo.core.problem import Problem as StarmapParallelization".into(),
        ],
    );
}

#[test]
fn deprecated_in_pymoo_feasible_key() {
    let rule = "deprecated-in-pymoo";
    let imports = "from pymoo.optimize import minimize\nres = minimize(problem, algorithm)\n";
    for (call, reports, after) in [
        ("res.pop.get(\"feasible\")", 1, "res.pop.get(\"FEAS\")"),
        (
            "f\"{res.opt.get('F', 'feasible')}\"",
            1,
            "f\"{res.opt.get('F', 'FEAS')}\"",
        ),
        ("pop.get('feasible')", 1, "pop.get('feasible')"),
        (
            "run.population.get('feasible')",
            1,
            "run.population.get('feasible')",
        ),
    ] {
        let source = format!("{imports}{call}\n");
        assert_eq!(check(rule, &source).len(), reports, "{call}");
        assert_eq!(fix(rule, &source), format!("{imports}{after}\n"));
    }
    let silent: Vec<String> = [
        "res.pop.get('feasible', None)",
        "res.pop.get('feasible', default=1)",
        "res.pop.get(key)",
        "res.pop.set('feasible')",
        "settings.get('feasible')",
        "with pytest.warns(DeprecationWarning):\n    res.pop.get('feasible')",
        "pop = {}\npop.get('feasible')",
        "pop = json.load(f)\nimport json\npop.get('feasible')",
        "opt = dict(feasible=1)\nopt.get('feasible')",
    ]
    .iter()
    .map(|code| format!("{imports}{code}\n"))
    .collect();
    assert_silent(rule, &silent);
}

#[test]
fn elementwise_runner_wraps_a_bare_starmap() {
    let rule = "elementwise-runner";
    let call = "problem = MyProblem(elementwise_runner=pool.starmap)\n";
    let wrapped = "problem = MyProblem(elementwise_runner=StarmapParallelization(pool.starmap))\n";
    for (imports, after) in [
        (
            "import pymoo\n",
            "import pymoo\nfrom pymoo.parallelization import StarmapParallelization\n",
        ),
        (
            "from pymoo.core.problem import StarmapParallelization\n",
            "from pymoo.core.problem import StarmapParallelization\n",
        ),
    ] {
        let source = format!("{imports}{call}");
        assert_eq!(spans(rule, &source), ["elementwise_runner=pool.starmap"]);
        assert_eq!(fix(rule, &source), format!("{after}{wrapped}"));
    }
    let taken = format!("import pymoo\nStarmapParallelization = 1\n{call}");
    assert!(check(rule, &taken)[0].fix.is_none());
    assert_silent(
        rule,
        &["import pymoo\nMyProblem(elementwise_runner=runner)\n".into()],
    );
}

#[test]
fn elementwise_runner_on_a_problem_that_never_calls_it() {
    let rule = "elementwise-runner";
    let source = problem("Problem", "super().__init__(**kwargs)", "pass");
    let built = format!("{source}Bounded(elementwise_runner=runner, k=1)\n");
    assert_eq!(spans(rule, &built), ["elementwise_runner=runner"]);
    assert_eq!(fix(rule, &built), format!("{source}Bounded(k=1)\n"));

    let elementwise = problem("ElementwiseProblem", "super().__init__(**kwargs)", "pass");
    let flagged = problem("Problem", "super().__init__(elementwise=True)", "pass");
    assert_silent(
        rule,
        &[
            format!("{source}Bounded(elementwise_runner=runner, elementwise=True)\n"),
            format!("{source}Bounded(elementwise_runner=runner, **options)\n"),
            format!("{source}Other(elementwise_runner=runner)\n"),
            format!("{elementwise}Bounded(elementwise_runner=runner)\n"),
            format!("{flagged}Bounded(elementwise_runner=runner)\n"),
        ],
    );
}

#[test]
fn evaluate_indexing_columns_of_one_solution() {
    let rule = "evaluate-indexing";
    for (before, after) in [
        (
            "out['F'] = x[:, 0] + x[ : , 1:]",
            "out['F'] = x[0] + x[ 1:]",
        ),
        ("out['F'] = x[:, (0)]", "out['F'] = x[(0)]"),
        (
            "out['F'] = [x[:, i] for i in y]",
            "out['F'] = [x[i] for i in y]",
        ),
        // Nothing is left to write here.
        ("out['F'] = x[:,]", "out['F'] = x[:,]"),
    ] {
        let source = problem("ElementwiseProblem", "pass", before);
        assert!(!check(rule, &source).is_empty(), "{before}");
        assert_eq!(
            fix(rule, &source),
            problem("ElementwiseProblem", "pass", after)
        );
    }
    let read = "out['F'] = x[:, 0]";
    let base = "ElementwiseProblem";
    assert_silent(
        rule,
        &[
            problem(base, "super().__init__(elementwise=False)", read),
            problem(base, "pass", "x = np.atleast_2d(x); out['F'] = x[:, 0]"),
            problem(base, "pass", "out['F'] = y[:, 0] + x[1:, 0] + x[0]"),
            problem(base, "pass", "f = lambda x: x[:, 0]; out['F'] = f(x)"),
            problem("Problem", "pass", read),
            problem("Other", "pass", read),
            problem(base, "pass", read).replace("_evaluate", "other"),
        ],
    );
}

#[test]
fn evaluate_indexing_rows_of_the_population() {
    let rule = "evaluate-indexing";
    let source = problem("Problem", "pass", "out['F'] = x[0] ** 2 + x[1] ** 2");
    assert_eq!(spans(rule, &source), ["x[0]", "x[1]"]);
    assert_eq!(
        fix(rule, &source),
        problem("Problem", "pass", "out['F'] = x[:, 0] ** 2 + x[:, 1] ** 2")
    );
    let mixed = problem("Problem", "pass", "out['F'] = x[0][1] + y[x[2], 1] + x[3]");
    assert_eq!(spans(rule, &mixed), ["x[3]"]);

    let read = "out['F'] = x[0]";
    let mut sources: Vec<String> = [
        "out['F'] = x[0] + x.sum()",
        "out['F'] = x[0] + x[0, 1]",
        "out['F'] = x[0] + x[-1]",
        "out['F'] = [x[0] for _ in y]",
        "out['F'] = apply(lambda: x[0])",
        "x = x[0]",
    ]
    .iter()
    .map(|body| problem("Problem", "pass", body))
    .collect();
    for init in [
        "super().__init__(elementwise=flag)",
        "super().__init__(elementwise_evaluation=True)",
        "super().__init__(n_var=2, **kwargs)",
    ] {
        sources.push(problem("Problem", init, read));
    }
    sources.push(problem("ElementwiseProblem", "pass", read));
    assert_silent(rule, &sources);
    let off = problem("Problem", "super().__init__(elementwise=False)", read);
    assert_eq!(spans(rule, &off), ["x[0]"]);
}

#[test]
fn evaluate_returns_value_writes_to_out() {
    let rule = "evaluate-returns-value";
    for (before, after) in [
        (
            "return (x**2).sum(axis=1)",
            "out[\"F\"] = (x**2).sum(axis=1)",
        ),
        ("return(x)", "out[\"F\"] = (x)"),
        ("return x, 1", "out[\"F\"] = x, 1"),
    ] {
        let source = problem("Problem", "pass", before);
        assert_eq!(spans(rule, &source), [before]);
        assert_eq!(fix(rule, &source), problem("Problem", "pass", after));
    }
    let mut sources: Vec<String> = [
        "return",
        "return None",
        "return NotImplemented",
        "return fill(x, out)",
        "out['F'] = 1; return x",
        "f = lambda: x",
    ]
    .iter()
    .map(|body| problem("Problem", "pass", body))
    .collect();
    let read = "return x";
    sources.push(problem("Other", "pass", read));
    sources.push(problem("Problem", "pass", read).replace("_evaluate", "other"));
    sources.push(problem("Problem", "pass", read).replace("x, out", "x"));
    assert_silent(rule, &sources);
}

#[test]
fn has_terminated_assignment_on_a_loaded_object() {
    let rule = "has-terminated-assignment";
    let set = "checkpoint.has_terminated = False";
    for load in [
        "(checkpoint,) = np.load('c.npy', allow_pickle=True).flatten()",
        "checkpoint = pickle.load(f)",
        "checkpoint, other = dill.load(f), 1",
        "from joblib import load\ncheckpoint = load('c')",
    ] {
        let source = format!("import dill, pickle, pymoo\nimport numpy as np\n{load}\n{set}\n");
        assert_eq!(spans(rule, &source), [set], "{load}");
        assert!(check(rule, &source)[0].fix.is_none());
    }
    let loaded = "import pickle, pymoo\ncheckpoint = pickle.load(f)\n";
    assert_silent(
        rule,
        &[
            format!("import pymoo\ncheckpoint = Job()\n{set}\n"),
            format!("{loaded}checkpoint.has_terminated = True\n"),
            format!("{loaded}job.has_terminated = False\n"),
            format!("{loaded}checkpoint.other = False\n"),
        ],
    );
}

#[test]
fn hv_reference_point_forms() {
    let rule = "hv-reference-point";
    let imports = "from pymoo.indicators.hv import HV, Hypervolume\n";
    for point in [
        "res.F.max(axis=0)",
        "F.max(0)",
        "np.max(F, axis=0)",
        "np.amax(F, axis=0)",
    ] {
        let source = format!("{imports}hv = HV(ref_point={point})(res.F)\n");
        assert_eq!(spans(rule, &source), [format!("ref_point={point}")]);
        assert_eq!(check(rule, &source)[0].severity, Severity::Warning);
        assert_eq!(
            fix(rule, &source),
            source.replace(point, &format!("{point} * 1.1"))
        );
    }
    let empty = format!("{imports}Hypervolume()\n");
    let diagnostics = check(rule, &empty);
    assert_eq!(spans(rule, &empty), ["Hypervolume()"]);
    assert_eq!(diagnostics[0].severity, Severity::Error);
    assert!(diagnostics[0].fix.is_none());

    let silent: Vec<String> = [
        "HV(ref_point=np.array([1.1, 1.1]))",
        "HV(ref_point=F.max(axis=0) * 1.1)",
        "HV(ref_point=F.max(axis=1))",
        "HV(ref_point=F.min(axis=0))",
        "HV(ref_point=F.max())",
        "HV(pf=pf)",
        "Other()",
    ]
    .iter()
    .map(|call| format!("{imports}{call}\n"))
    .collect();
    assert_silent(rule, &silent);
}

#[test]
fn ignored_problem_keyword_forms() {
    let rule = "ignored-problem-keyword";
    let init = |arguments: &str| {
        problem(
            "Problem",
            &format!("super().__init__(n_var=3{arguments})"),
            "pass",
        )
    };
    for (before, spans_before, severity, after) in [
        (
            ", elementwise_evaluation=True, parallelization=('starmap', pool.starmap)",
            vec![
                "elementwise_evaluation=True",
                "parallelization=('starmap', pool.starmap)",
            ],
            Severity::Error,
            ", parallelization=('starmap', pool.starmap)",
        ),
        (
            ", type_var=int",
            vec!["type_var=int"],
            Severity::Warning,
            ", vtype=int",
        ),
        (
            ", type_var=int, vtype=int",
            vec!["type_var=int"],
            Severity::Warning,
            ", vtype=int",
        ),
        (
            ", elementwise_evaluation=False",
            vec![],
            Severity::Error,
            ", elementwise_evaluation=False",
        ),
    ] {
        let source = init(before);
        assert_eq!(spans(rule, &source), spans_before);
        assert!(check(rule, &source).iter().all(|d| d.severity == severity));
        assert_eq!(fix(rule, &source), init(after));
    }
}

#[test]
fn ignored_problem_keyword_finds_each_way_to_set_up_a_problem() {
    let rule = "ignored-problem-keyword";
    for init in [
        "Problem.__init__(self, type_var=int)",
        "ElementwiseProblem.__init__(self, type_var=int)",
        "self.inner = Problem(type_var=int)",
    ] {
        let source = problem("Problem", init, "pass");
        assert_eq!(spans(rule, &source), ["type_var=int"], "{init}");
    }
    let init = "super().__init__(type_var=int)";
    assert_silent(
        rule,
        &[
            problem("Other", init, "pass"),
            problem("Problem", "Other(type_var=int)", "pass"),
            problem("Problem", "super().setup(type_var=int)", "pass"),
        ],
    );
}

#[test]
fn indicator_normalize_ignored_forms() {
    let rule = "indicator-normalize-ignored";
    let imports = "from pymoo.indicators.gd import GD\nfrom pymoo.indicators.igd import IGD\n";
    let source = format!("{imports}igd = IGD(pf, normalize=True)(res.F)\n");
    assert_eq!(spans(rule, &source), ["normalize"]);
    assert!(
        check(rule, &source)[0]
            .message
            .starts_with("normalize is not read by IGD,")
    );
    assert_eq!(
        fix(rule, &source),
        source.replace("normalize=", "zero_to_one=")
    );
    let silent: Vec<String> = [
        "GD(pf, normalize=False)",
        "GD(pf, normalize=True, zero_to_one=True)",
        "scale(pf, normalize=True)",
    ]
    .iter()
    .map(|call| format!("{imports}{call}\n"))
    .collect();
    assert_silent(rule, &silent);
}

#[test]
fn minimize_ignored_keyword_fixes() {
    let rule = "minimize-ignored-keyword";
    let imports = "from pymoo.optimize import minimize\n";
    for (before, reports, after) in [
        (
            "minimize(p, a, n_gen=200, random_state=1)",
            2,
            "minimize(p, a, termination=(\"n_gen\", 200), seed=1)",
        ),
        (
            "minimize(p, a, max_gen=(n + 1))",
            1,
            "minimize(p, a, termination=(\"n_gen\", (n + 1)))",
        ),
        (
            "minimize(p, a, n_evals=n, seed=1)",
            1,
            "minimize(p, a, termination=(\"n_evals\", n), seed=1)",
        ),
        (
            "minimize(p, a, **o, random_seed=1)",
            1,
            "minimize(p, a, **o, seed=1)",
        ),
    ] {
        let source = format!("{imports}{before}\n");
        assert_eq!(check(rule, &source).len(), reports, "{before}");
        assert_eq!(fix(rule, &source), format!("{imports}{after}\n"));
    }
}

#[test]
fn minimize_ignored_keyword_without_a_fix() {
    let rule = "minimize-ignored-keyword";
    let imports = "from pymoo.optimize import minimize\n";
    for (call, reports) in [
        ("minimize(p, a, ('n_gen', 5), n_gen=7)", 1),
        ("minimize(p, a, termination=t, n_gen=7)", 1),
        ("minimize(p, a, n_gen=7, **options)", 1),
        ("minimize(*arguments, n_gen=7)", 1),
        ("minimize(p, a, n_gen=7, n_eval=100)", 2),
        ("minimize(p, a, random_state=1, random_seed=1)", 2),
        ("minimize(p, a, random_state=1, seed=1)", 0),
        ("minimize(p, a, termination=('n_gen', 7), verbose=True)", 0),
        ("other(p, a, n_gen=7)", 0),
    ] {
        let source = format!("{imports}{call}\n");
        assert_eq!(check(rule, &source).len(), reports, "{call}");
        assert_eq!(fix(rule, &source), source);
    }
}

#[test]
fn moead_arguments_fixes() {
    let rule = "moead-arguments";
    let moead = "from pymoo.algorithms.moo.moead import MOEAD, ParallelMOEAD\n";
    let pbi = format!("{moead}from pymoo.decomposition.pbi import PBI\n");
    for (imports, before, reports, after) in [
        (
            &*pbi,
            "MOEAD(ref_dirs, pop_size=100, decomposition=\"pbi\")",
            2,
            "MOEAD(ref_dirs, decomposition=PBI())",
        ),
        (
            moead,
            "ParallelMOEAD(pop_size=100, ref_dirs=ref_dirs)",
            1,
            "ParallelMOEAD(ref_dirs=ref_dirs)",
        ),
        // The fix needs an import of the class.
        (
            &*pbi,
            "MOEAD(d, decomposition='tchebi')",
            1,
            "MOEAD(d, decomposition='tchebi')",
        ),
        (
            &*pbi,
            "MOEAD(d, decomposition='auto')",
            1,
            "MOEAD(d, decomposition='auto')",
        ),
        (
            &*pbi,
            "MOEAD(d, decomposition=f'{x}')",
            1,
            "MOEAD(d, decomposition=f'{x}')",
        ),
        (
            &*pbi,
            "MOEAD(d, decomposition=PBI())",
            0,
            "MOEAD(d, decomposition=PBI())",
        ),
        (&*pbi, "NSGA2(pop_size=100)", 0, "NSGA2(pop_size=100)"),
    ] {
        let source = format!("{imports}{before}\n");
        assert_eq!(check(rule, &source).len(), reports, "{before}");
        assert_eq!(fix(rule, &source), format!("{imports}{after}\n"));
    }
    for (text, class, module) in [
        ("tchebi", "Tchebicheff", "tchebicheff"),
        ("weighted-sum", "WeightedSum", "weighted_sum"),
        ("asf", "ASF", "asf"),
        ("perp_dist", "PerpendicularDistance", "perp_dist"),
    ] {
        let source = format!(
            "{moead}from pymoo.decomposition.{module} import {class}\nMOEAD(d, decomposition='{text}')\n"
        );
        let after = source.replace(&format!("'{text}'"), &format!("{class}()"));
        assert_eq!(fix(rule, &source), after);
    }
}

#[test]
fn mutation_prob_per_individual_forms() {
    let rule = "mutation-prob-per-individual";
    let imports = "\
from pymoo.operators.mutation.bitflip import BFM
from pymoo.operators.mutation.pm import PM
";
    for value in [
        "1 / problem.n_var",
        "1.0/n * 2",
        "0.05",
        ".2",
        "0.0",
        "1 // n",
    ] {
        let source = format!("{imports}PM(prob={value}, eta=20)\n");
        assert_eq!(spans(rule, &source), ["prob"], "{value}");
        assert_eq!(fix(rule, &source), source.replace("prob=", "prob_var="));
    }
    let silent: Vec<String> = [
        "PM(prob=0.1, prob_var=0.1)",
        "PM(prob=0.21)",
        "PM(prob=1.0)",
        "PM(prob=0)",
        "BFM(prob=rate)",
        "BFM(prob=2 / n)",
        "BFM(prob=1 * n)",
        "SBX(prob=0.1)",
    ]
    .iter()
    .map(|call| format!("{imports}{call}\n"))
    .collect();
    assert_silent(rule, &silent);
}

#[test]
fn n_constr_keyword_example() {
    let rule = "n-constr-keyword";
    let init = "super().__init__(n_var=4, n_obj=2, n_constr=4, xl=xl, xu=xu)";
    let source = problem("Problem", init, "pass");
    assert_eq!(spans(rule, &source), ["n_constr"]);
    assert_eq!(
        fix(rule, &source),
        source.replace("n_constr=", "n_ieq_constr=")
    );
    assert_silent(
        rule,
        &[
            problem(
                "Problem",
                "super().__init__(n_constr=1, n_ieq_constr=1)",
                "pass",
            ),
            problem("Problem", "settings(n_constr=1)", "pass"),
            problem("Other", init, "pass"),
        ],
    );
}

const SEEDED_IMPORTS: &str = "\
import numpy as np
from pymoo.core.sampling import Sampling
from pymoo.optimize import minimize
";

#[test]
fn numpy_seed_ignored_example() {
    let rule = "numpy-seed-ignored";
    let before = format!(
        "{SEEDED_IMPORTS}
class MySampling(Sampling):
    def _do(self, problem, n_samples, **kwargs):
        return np.random.random((n_samples, problem.n_var))

np.random.seed(1)
res = minimize(problem, NSGA2(pop_size=100, sampling=MySampling()), ('n_gen', 200))
"
    );
    assert_eq!(
        spans(rule, &before),
        [
            "np.random.random((n_samples, problem.n_var))",
            "np.random.seed(1)"
        ]
    );
    let after = format!(
        "{SEEDED_IMPORTS}
class MySampling(Sampling):
    def _do(self, problem, n_samples, random_state=None, **kwargs):
        rng = np.random.default_rng() if random_state is None else random_state
        return rng.random((n_samples, problem.n_var))

res = minimize(problem, NSGA2(pop_size=100, sampling=MySampling()), ('n_gen', 200), seed=1)
"
    );
    assert_eq!(fix(rule, &before), after);
    assert_silent(rule, &[after]);
}

#[test]
fn numpy_seed_ignored_moves_the_seed() {
    let rule = "numpy-seed-ignored";
    for (before, after) in [
        // Another draw still needs the seed.
        (
            "np.random.seed(3)\nx = np.random.rand(2)\nminimize(p, a,)\n",
            "np.random.seed(3)\nx = np.random.rand(2)\nminimize(p, a, seed=3,)\n",
        ),
        (
            "np.random.seed(seed=3)  # fixed\nminimize(p, a)\n",
            "  # fixed\nminimize(p, a, seed=3)\n",
        ),
        (
            "np.random.seed(3); r = minimize(p, a)\n",
            "pass; r = minimize(p, a, seed=3)\n",
        ),
        (
            "if x:\n    np.random.seed(3)\nminimize(p, a)\n",
            "if x:\n    pass\nminimize(p, a, seed=3)\n",
        ),
        (
            "def f():\n    np.random.seed(3)\n    return minimize(p, a)\nminimize(p, b)\n",
            "def f():\n    return minimize(p, a, seed=3)\nminimize(p, b)\n",
        ),
        (
            "np.random.seed(1)\nr1 = minimize(p, a)\nnp.random.seed(1)\nr2 = minimize(p, b)\n",
            "r1 = minimize(p, a, seed=1)\nr2 = minimize(p, b, seed=1)\n",
        ),
        (
            "np.random.seed(1)\nr1 = minimize(p, a)\ndef f():\n    np.random.seed(2)\n    return minimize(p, b)\n",
            "r1 = minimize(p, a, seed=1)\ndef f():\n    return minimize(p, b, seed=2)\n",
        ),
        (
            "np.random.seed(1)\ndef f(x=minimize(p, a)):\n    np.random.seed(2)\n    return minimize(p, b)\n",
            "def f(x=minimize(p, a, seed=1)):\n    return minimize(p, b, seed=2)\n",
        ),
    ] {
        let source = format!("{SEEDED_IMPORTS}{before}");
        let expected_diags = before.matches("np.random.seed(").count();
        assert_eq!(spans(rule, &source).len(), expected_diags, "{before}");
        assert_eq!(fix(rule, &source), format!("{SEEDED_IMPORTS}{after}"));
    }
    for body in [
        "np.random.seed(SEED)\nminimize(p, a)\n",
        "np.random.seed()\nminimize(p, a)\n",
        "def f():\n    np.random.seed(3)\nminimize(p, a)\n",
    ] {
        let source = format!("{SEEDED_IMPORTS}{body}");
        let diagnostics = check(rule, &source);
        assert_eq!(diagnostics.len(), 1, "{body}");
        assert!(diagnostics[0].fix.is_none(), "{body}");
    }
    let silent = [
        "minimize(p, a, seed=1)",
        "minimize(p, a, random_state=1)",
        "minimize(p, a, **options)",
        "minimize(*args)",
        "minimize(p, NSGA2(seed=1))",
        "a = NSGA2(seed=1)\nminimize(p, a)",
        "scipy.optimize.minimize(p, a)",
    ]
    .map(|run| format!("{SEEDED_IMPORTS}np.random.seed(1)\n{run}\n"));
    assert_silent(rule, &silent);
}

fn sampling(parameters: &str, body: &str) -> String {
    format!(
        "{SEEDED_IMPORTS}
class Draws(Sampling):
    def _do({parameters}):
        {body}
"
    )
}

#[test]
fn numpy_seed_ignored_operator_draws() {
    let rule = "numpy-seed-ignored";
    let rng = "rng = np.random.default_rng() if random_state is None else random_state";
    for (parameters, body, fixed_parameters, fixed_body) in [
        (
            "self, problem, n, random_state=None",
            "return np.random.rand(n, 2) + np.random.randn()",
            "self, problem, n, random_state=None",
            format!("{rng}\n        return rng.random((n, 2)) + rng.standard_normal()"),
        ),
        (
            "self, problem, *args",
            "\"\"\"Draw.\"\"\"\n        return np.random.randint(0, 2, size=n)",
            "self, problem, *args, random_state=None",
            format!("\"\"\"Draw.\"\"\"\n        {rng}\n        return rng.integers(0, 2, size=n)"),
        ),
        (
            "self, problem, n, random_state=None",
            "return np.random.random(), (lambda rng: np.random.random())(0)",
            "self, problem, n, random_state=None",
            format!("{rng}\n        return rng.random(), (lambda rng: np.random.random())(0)"),
        ),
        (
            "self, problem, n, random_state=None",
            "b = [np.random.random() for rng in range(n)]\n        return np.random.random(n)",
            "self, problem, n, random_state=None",
            format!(
                "{rng}\n        b = [np.random.random() for rng in range(n)]\n        return rng.random(n)"
            ),
        ),
        (
            "self, problem, n, random_state=None",
            "return [i for i in np.random.permutation(n)]",
            "self, problem, n, random_state=None",
            format!("{rng}\n        return [i for i in rng.permutation(n)]"),
        ),
        (
            "self, problem, n, random_state=None",
            "return (lambda a=np.random.random(): a)()",
            "self, problem, n, random_state=None",
            format!("{rng}\n        return (lambda a=rng.random(): a)()"),
        ),
        (
            "self, problem, n, random_state=None",
            "return np.random.random(), [np.random.random() for _ in range(n)]",
            "self, problem, n, random_state=None",
            format!("{rng}\n        return rng.random(), [rng.random() for _ in range(n)]"),
        ),
        (
            "self, problem, n, random_state=None",
            "return [np.random.random() + np.random.randn() for _ in range(n)]",
            "self, problem, n, random_state=None",
            format!(
                "{rng}\n        return [rng.random() + rng.standard_normal() for _ in range(n)]"
            ),
        ),
    ] {
        let source = sampling(parameters, body);
        assert_eq!(
            fix(rule, &source),
            sampling(fixed_parameters, &fixed_body),
            "{body}"
        );
    }
    let one_line = format!(
        "{SEEDED_IMPORTS}class D(Sampling):\n    def _do(self, n): return np.random.random(n)\n"
    );
    assert_eq!(
        fix(rule, &one_line),
        format!(
            "{SEEDED_IMPORTS}class D(Sampling):\n    def _do(self, n, random_state=None): {rng}; return rng.random(n)\n"
        )
    );
    for body in [
        "return np.random.random_integers(3)",
        "return np.random.rand(*shape)",
        "rng = 1; return np.random.random(rng)",
    ] {
        let diagnostics = check(rule, &sampling("self, n", body));
        assert_eq!(diagnostics.len(), 1, "{body}");
        assert!(diagnostics[0].fix.is_none(), "{body}");
    }
    let mut silent = [
        "return np.random.default_rng(1).random(n)",
        "return np.random.RandomState(1).rand(n)",
        "np.random.set_state(np.random.get_state())",
        "return random_state.random(n)",
        "def draw():\n            return np.random.random(n)",
    ]
    .map(|body| sampling("self, n", body))
    .to_vec();
    silent.push(sampling("self, n", "return np.random.random(n)").replace("(Sampling)", "(Other)"));
    silent.push(sampling("self, n", "return np.random.random(n)").replace("_do", "draw"));
    assert_silent(rule, &silent);
}

#[test]
fn numpy_seed_ignored_operator_draw_scoping() {
    let rule = "numpy-seed-ignored";
    let rng = "rng = np.random.default_rng() if random_state is None else random_state";
    for (body, fixed_body) in [
        (
            "return np.random.random(), (lambda: ((rng := 0), np.random.random()))()",
            format!(
                "{rng}\n        return rng.random(), (lambda: ((rng := 0), np.random.random()))()"
            ),
        ),
        (
            "return (lambda: ((rng := 0), np.random.random()))(), np.random.random()",
            format!(
                "{rng}\n        return (lambda: ((rng := 0), np.random.random()))(), rng.random()"
            ),
        ),
        (
            "return [1 for a[np.random.randint(5)] in range(n)]",
            format!("{rng}\n        return [1 for a[rng.integers(5)] in range(n)]"),
        ),
    ] {
        let params = "self, problem, n, random_state=None";
        assert_eq!(
            fix(rule, &sampling(params, body)),
            sampling(params, &fixed_body),
            "{body}"
        );
    }

    let class_attr_rng = format!(
        "{SEEDED_IMPORTS}class D(Sampling):\n    rng = None\n    def _do(self, n): return np.random.random(n)\n"
    );
    assert_eq!(
        fix(rule, &class_attr_rng),
        format!(
            "{SEEDED_IMPORTS}class D(Sampling):\n    rng = None\n    def _do(self, n, random_state=None): {rng}; return rng.random(n)\n"
        )
    );

    for body in [
        "rng = None\n        del rng\n        return np.random.random(n)",
        "try:\n            pass\n        except ValueError as rng:\n            return np.random.random(n)",
    ] {
        let diagnostics = check(rule, &sampling("self, n", body));
        assert_eq!(diagnostics.len(), 1, "{body}");
        assert!(diagnostics[0].fix.is_none(), "{body}");
    }
}

#[test]
fn objectives_stacked_by_row_forms() {
    let rule = "objectives-stacked-by-row";
    let init = "super().__init__(n_var=2, n_obj=2)";
    let class = |base: &str, init: &str, body: &str| {
        let imports = "import autograd.numpy as anp\nimport numpy\nimport numpy as np\n";
        format!("{imports}{}", problem(base, init, body))
    };
    for call in [
        "np.array([f1, f2])",
        "np.asarray([f1, f2],)",
        "numpy.vstack([f1, *others])",
        "anp.stack([f1, f2])",
        "np.row_stack([f1, f2])",
    ] {
        let source = class("Problem", init, &format!("out['F'] = {call}"));
        assert_eq!(spans(rule, &source), [call]);
        let (module, rest) = call.split_once('.').expect("a module");
        let (_, list) = rest.split_once('(').expect("an argument");
        let stacked = format!("{module}.column_stack({list}");
        let result = fix(rule, &source);
        assert_eq!(result, source.replace(call, &stacked));
        assert_silent(rule, &[result]);
    }
    let stacked = "out['G'] = np.array([g1, g2])";
    let not_elementwise = "super().__init__(n_var=2, elementwise=False)";
    let source = class("Problem", not_elementwise, stacked);
    let diagnostics = check(rule, &source);
    assert_eq!(diagnostics.len(), 1);
    assert!(
        diagnostics[0]
            .message
            .ends_with("Write np.column_stack([g1, g2]).")
    );

    let mut sources: Vec<String> = [
        "out['F'] = np.array([f1, f2]).T",
        "out['F'] = np.array([f1])",
        "out['F'] = np.array([f(row) for row in x])",
        "out['F'] = np.stack([f1, f2], axis=1)",
        "out['F'] = np.array([f1, f2], float)",
        "out['F'] = np.array(values)",
        "out['F'] = np.concatenate([f1, f2])",
        "out['F'] = other.array([f1, f2])",
        "out['dF'] = np.array([f1, f2])",
        "self.out['F'] = np.array([f1, f2])",
        "out = np.array([f1, f2])",
    ]
    .iter()
    .map(|body| class("Problem", init, body))
    .collect();
    for init in [
        "super().__init__(n_var=2, elementwise=elementwise)",
        "super().__init__(n_var=2, elementwise_evaluation=True)",
        "super().__init__(n_var=2, **kwargs)",
    ] {
        sources.push(class("Problem", init, stacked));
    }
    sources.push(class("ElementwiseProblem", init, stacked));
    sources.push(class("Other", init, stacked));
    assert_silent(rule, &sources);
}

#[test]
fn positional_problem_bounds_fixes() {
    let rule = "positional-problem-bounds";
    for (before, after) in [
        (
            "super().__init__(2, 1, 0, np.zeros(2), np.ones(2))",
            "super().__init__(2, 1, 0, xl=np.zeros(2), xu=np.ones(2))",
        ),
        (
            "super().__init__(2, 1, 0, lower, xu=upper, vtype=int)",
            "super().__init__(2, 1, 0, xl=lower, xu=upper, vtype=int)",
        ),
        (
            "super().__init__(2, 1, 0, (low), 1.0, **kwargs)",
            "super().__init__(2, 1, 0, xl=(low), xu=1.0, **kwargs)",
        ),
        (
            "Problem.__init__(self, 2, 1, 0, -1, 1)",
            "Problem.__init__(self, 2, 1, 0, xl=-1, xu=1)",
        ),
        (
            "ElementwiseProblem.__init__(self, 2, 1, 0, low, xu=1)",
            "ElementwiseProblem.__init__(self, 2, 1, 0, xl=low, xu=1)",
        ),
        (
            "p = Problem(2, 1, 0, low, high)",
            "p = Problem(2, 1, 0, xl=low, xu=high)",
        ),
        (
            "p = ElementwiseProblem(2, 1, 0, low, # keep\n high)",
            "p = ElementwiseProblem(2, 1, 0, xl=low, # keep\n xu=high)",
        ),
    ] {
        let source = problem("Problem", before, "pass");
        let found = spans(rule, &source);
        assert_eq!(found.len(), 1, "{before}");
        assert!(found[0].starts_with('(') && before.ends_with(found[0]));
        let result = fix(rule, &source);
        assert_eq!(result, problem("Problem", after, "pass"));
        assert_silent(rule, &[result]);
    }
    let walrus = problem("Problem", "Problem(2, 1, 0, low := 0.0, 1)", "pass");
    assert!(check(rule, &walrus)[0].fix.is_none());

    let mut sources: Vec<String> = [
        "super().__init__(2, 1, 0, 0, xl)",
        "super().__init__(2, 1, 0, n_eq, xl, xu)",
        "super().__init__(2, 1, 0, n_eq)",
        "super().__init__(2, 1, 0, low, high, xu=1)",
        "super().__init__(2, 1, 0, n_eq, xl=0, xu=1)",
        "super().__init__(2, 1, 0, xl=0, xu=1)",
        "super().__init__(*counts, low, high)",
        "Problem.__init__(self, 2, 1, low, xu=1)",
        "Problem.__init__(self, 2, 1, 0, 0, xu=1)",
        "Other(2, 1, 0, low, high)",
    ]
    .iter()
    .map(|init| problem("Problem", init, "pass"))
    .collect();
    let init = "super().__init__(2, 1, 0, low, high)";
    sources.push(problem("Other", init, "pass"));
    assert_silent(rule, &sources);
}

const IN_PLACE: &str = "minimize(p, a, seed=1, copy_algorithm=False)";

fn runs(body: &str) -> String {
    let body = body.replace("RUN", IN_PLACE);
    format!("from pymoo.optimize import minimize\na = NSGA2()\n{body}\n")
}

#[test]
fn reused_algorithm_without_copy_forms() {
    let rule = "reused-algorithm-without-copy";
    for (body, message) in [
        ("x = RUN\ny = RUN.F", "a already ran"),
        (
            "RUN\nif x:\n    a = NSGA2()\nRUN\nprint(1)\nRUN",
            "a already",
        ),
        ("for p in ps:\n    out.append(RUN)", "This loop runs a"),
        ("while RUN.F.min() > 1:\n    pass", "This loop runs a"),
        (
            "for a in algorithms:\n    for p in ps:\n        x = RUN",
            "This loop runs a",
        ),
        (
            "for p in ps:\n    if x:\n        y = RUN",
            "This loop runs a",
        ),
        (
            "def f(a):\n    for p in ps:\n        x = RUN\n        [a for a in x]",
            "This loop runs a",
        ),
    ] {
        let source = runs(body);
        let diagnostics = check(rule, &source);
        assert_eq!(spans(rule, &source), ["copy_algorithm=False"], "{body}");
        assert!(diagnostics[0].message.starts_with(message), "{body}");
        let start = usize::from(diagnostics[0].range.start());
        let (before, after) = source.split_at(start);
        let result = fix(rule, &source);
        assert_eq!(
            result,
            format!("{before}{}", after.replacen("False", "True", 1))
        );
        assert_silent(rule, &[result]);
    }
    let silent = [
        "x = RUN\na = NSGA2()\ny = RUN",
        "x = RUN\nif x:\n    a = NSGA2()\ny = RUN",
        "x = RUN\na.termination = MaximumGenerationTermination(20)\ny = RUN",
        "x = RUN\ny = minimize(p, b, copy_algorithm=False)",
        "x = minimize(p, a)\ny = RUN",
        "x = RUN\ny = minimize(p, a, copy_algorithm=True)",
        "x = RUN\ndef f(a):\n    return RUN",
        "x = [RUN for a in xs]\ny = [RUN for a in ys]",
        "x = [RUN for a in xs]\ny = RUN",
        "for a in algorithms:\n    x = RUN",
        "for p, a in runs:\n    x = RUN",
        "for p in ps:\n    a = NSGA2()\n    x = RUN",
        "for p in ps:\n    x = minimize(p, NSGA2(), copy_algorithm=False)",
        "for p in ps:\n    if (a := build(p)):\n        x = RUN",
        "for x in RUN.X:\n    pass",
        "for p in ps:\n    pass\nelse:\n    x = RUN",
        "for p in ps:\n    def f(a):\n        return RUN",
        "def f(a):\n    for p in ps:\n        return RUN",
        "from scipy.optimize import minimize\nfor p in ps:\n    x = RUN",
    ]
    .map(runs);
    assert_silent(rule, &silent);
}

#[test]
fn setup_positional_termination_forms() {
    let rule = "setup-positional-termination";
    let imports = "\
from pymoo.algorithms.moo.nsga2 import NSGA2
from pymoo.termination import get_termination
import pymoo.termination
";
    let set_up = |call: &str| format!("{imports}a = NSGA2(pop_size=100)\n{call}\n");
    for (before, after) in [
        (
            "a.setup(problem, ('n_gen', 200), seed=1)",
            "a.setup(problem, termination=('n_gen', 200), seed=1)",
        ),
        (
            "a.setup(problem, get_termination('n_gen', 7))",
            "a.setup(problem, termination=get_termination('n_gen', 7))",
        ),
        (
            "a.setup(problem, (pymoo.termination.get_termination('n_gen', 7)),)",
            "a.setup(problem, termination=(pymoo.termination.get_termination('n_gen', 7)),)",
        ),
    ] {
        let source = set_up(before);
        assert_eq!(spans(rule, &source), [before]);
        let result = fix(rule, &source);
        assert_eq!(result, set_up(after));
        assert_silent(rule, &[result]);
    }
    for call in [
        "a.setup(problem, ('n_gen', 7), True)",
        "a.setup(problem, ('n_gen', 7), termination=t)",
        "a.setup(problem, ('n_gen', 7), **options)",
    ] {
        let diagnostics = check(rule, &set_up(call));
        assert_eq!(diagnostics.len(), 1, "{call}");
        assert!(diagnostics[0].fix.is_none(), "{call}");
    }
    let mut silent = [
        "a.setup(problem, termination=('n_gen', 7))",
        "a.setup(problem, verbose)",
        "a.setup(problem, (7, 'n_gen'))",
        "a.setup(problem, ())",
        "a.setup(*problem, ('n_gen', 7))",
        "a.start(problem, ('n_gen', 7))",
        "box.setup(problem, ('n_gen', 7))",
        "a = Box()\na.setup(problem, ('n_gen', 7))",
        "def f(a):\n    a.setup(problem, ('n_gen', 7))",
    ]
    .map(set_up)
    .to_vec();
    silent.push(set_up("a.setup(problem, ('n_gen', 7))").replace("NSGA2(pop", "Box(pop"));
    assert_silent(rule, &silent);
}

#[test]
fn unread_history_forms() {
    let rule = "unread-history";
    let import = "from pymoo.optimize import minimize\n";
    let run =
        "res = minimize(problem, a, ('n_gen', 200), seed=1, save_history=True)\nprint(res.F)\n";
    let source = format!("{import}{run}");
    assert_eq!(spans(rule, &source), ["save_history=True"]);
    assert_eq!(
        fix(rule, &source),
        source.replace(", save_history=True", "")
    );

    // A name is not a read of the attribute, and a comment is not code.
    let named = format!("{import}history = [] # res.history\n{run}");
    assert_eq!(spans(rule, &named).len(), 1);
    let commented = source.replace("seed=1, save", "seed=1, # all\n save");
    assert!(check(rule, &commented)[0].fix.is_none());

    let mut silent = [
        "print(res.history)",
        "print(res.algorithm.save_history)",
        "getattr(res, 'history')",
        "print(f'history {res}')",
        "import pickle",
        "from joblib import dump",
        "import dill as d",
    ]
    .map(|line| format!("{source}{line}\n"))
    .to_vec();
    silent.push(source.replace("=True", "=False"));
    silent.push(source.replace("=True", "=keep"));
    silent.push(source.replace("pymoo", "scipy"));
    silent.push(format!(
        "{import}def f():\n    return minimize(p, a, save_history=True)\n"
    ));
    silent.push(format!(
        "{import}class Run:\n    res = minimize(p, a, save_history=True)\n"
    ));
    assert_silent(rule, &silent);
}

#[test]
fn unseeded_run_forms() {
    let rule = "unseeded-run";
    let imports = "import numpy as np\nfrom pymoo.optimize import minimize\n";
    for (before, after) in [
        (
            "minimize(problem, NSGA2(pop_size=100), ('n_gen', 200))",
            "minimize(problem, NSGA2(pop_size=100), ('n_gen', 200), seed=1)",
        ),
        (
            "minimize(\n    problem,\n    a,  # fast\n)",
            "minimize(\n    problem,\n    a, seed=1,  # fast\n)",
        ),
        ("minimize(p, (a))", "minimize(p, (a), seed=1)"),
        ("minimize()", "minimize(seed=1)"),
    ] {
        let source = format!("{imports}res = {before}\n");
        assert_eq!(spans(rule, &source), [before]);
        let result = fix(rule, &source);
        assert_eq!(result, format!("{imports}res = {after}\n"));
        assert_silent(rule, &[result]);
    }
    let silent = [
        "minimize(p, a, seed=1)",
        "minimize(p, a, seed=None)",
        "minimize(p, a, random_state=1)",
        "minimize(p, a, random_seed=1)",
        "minimize(p, a, **options)",
        "minimize(p, *rest)",
        "minimize(p, NSGA2(pop_size=20, seed=1))",
        "a = NSGA2(seed=1)\nminimize(p, a)",
        "a = NSGA2(seed=1)\nminimize(p, algorithm=a)",
        "np.random.seed(1)\nminimize(p, a)",
        "from scipy.optimize import minimize\nminimize(f, x)",
    ]
    .map(|run| format!("{imports}{run}\n"));
    assert_silent(rule, &silent);
}

#[test]
fn audit8b_pymoo_regressions() {
    // P0 #1: MixedVariableGA from pymoo.core.mixed is recognized by setup-positional-termination.
    let mixed_ga = "from pymoo.core.mixed import MixedVariableGA\nalg = MixedVariableGA(pop_size=20)\nalg.setup(problem, ('n_gen', 10))\n";
    assert_eq!(spans("setup-positional-termination", mixed_ga).len(), 1);

    // P0 #2: Rebound pickle import does not trigger has-terminated-assignment.
    let rebound_pickle = "import pickle\nimport pymoo\npickle = fake_loader\nalg = pickle.load(f)\nalg.has_terminated = False\n";
    assert!(check("has-terminated-assignment", rebound_pickle).is_empty());

    // P0 #3: Rebound collections/json import does not suppress deprecated-in-pymoo on pop.get("feasible").
    let rebound_json =
        "import json\nimport pymoo\njson = custom\npop = json.loads(raw)\npop.get('feasible')\n";
    assert_eq!(check("deprecated-in-pymoo", rebound_json).len(), 1);

    // P0 #4: alg = alg.result() after minimize is still reported.
    let self_assign = "from pymoo.optimize import minimize\nres = minimize(problem, alg, ('n_gen', 10))\nalg = alg.result()\n";
    assert_eq!(check("algorithm-read-after-minimize", self_assign).len(), 1);

    // P0 #5: Multiline attribute read `res.\n history` suppresses unread-history.
    let multiline_history = "from pymoo.optimize import minimize\nres = minimize(problem, a, ('n_gen', 20), save_history=True)\nprint((res.\n    history))\n";
    assert!(check("unread-history", multiline_history).is_empty());

    // P1 #1: evaluate-indexing inserts `:, ` after `[` without gluing `else(x)[1]`.
    let glued_sub = "from pymoo.core.problem import Problem\nclass P(Problem):\n    def _evaluate(self, x, out):\n        out['F'] = x[0] if ok else(x)[1]\n";
    let fixed_sub = fix("evaluate-indexing", glued_sub);
    assert!(
        fixed_sub.contains("x[:, 0] if ok else(x)[:, 1]"),
        "{fixed_sub}"
    );

    // P1 #2: numpy-seed-ignored preserves keyword boundary on `else(np.random).rand()`.
    let glued_rng = "import numpy as np\nfrom pymoo.core.mutation import Mutation\nclass M(Mutation):\n    def _do(self, problem, X):\n        return 0 if ok else(np.random).rand()\n";
    let fixed_rng = fix("numpy-seed-ignored", glued_rng);
    assert!(
        fixed_rng.contains("0 if ok else rng.random()"),
        "{fixed_rng}"
    );

    // P1 #3 & #4: numpy-seed-ignored withholds fix on method-local numpy import or global random_state.
    let local_np = "from pymoo.core.mutation import Mutation\nclass M(Mutation):\n    def _do(self, problem, X):\n        import numpy as np\n        return np.random.rand()\n";
    let diags_local = check("numpy-seed-ignored", local_np);
    assert_eq!(diags_local.len(), 1);
    assert!(diags_local[0].fix.is_none());

    let global_rs = "import numpy as np\nfrom pymoo.core.mutation import Mutation\nclass M(Mutation):\n    def _do(self, problem, X):\n        global random_state\n        return np.random.rand()\n";
    let diags_global = check("numpy-seed-ignored", global_rs);
    assert_eq!(diags_global.len(), 1);
    assert!(diags_global[0].fix.is_none());
}
