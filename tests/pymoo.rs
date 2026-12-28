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
