use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/per-value-scipy-call",
    name: "per-value-scipy-call",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Call array-aware SciPy functions once on the entire input.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(parent) = checker.semantic().current_expression_parent() else {
        return;
    };
    let (elt, generators) = match parent {
        Expr::ListComp(comp) => (&comp.elt, &comp.generators),
        Expr::Generator(comp) => (&comp.elt, &comp.generators),
        _ => return,
    };
    let [generator] = generators.as_slice() else {
        return;
    };
    let Expr::Name(target) = &generator.target else {
        return;
    };
    if elt.range() != call.range() || !generator.ifs.is_empty() || generator.is_async {
        return;
    }
    let Some(kind) = classify(checker, call, target.id.as_str()) else {
        return;
    };
    let message = match kind {
        Kind::Percentile => {
            "Pass all percentiles to scoreatpercentile at once to sort the data only once."
        }
        Kind::Frozen => {
            "Pass all distribution parameters in one call instead of freezing a distribution for each value."
        }
        Kind::Qualified | Kind::Imported => {
            "Pass the array to this SciPy function in one call instead of calling it for each element."
        }
    };
    let mut span = call.range();
    let mut fix = None;
    if matches!(kind, Kind::Qualified)
        && let [arg] = &*call.arguments.args
        && call.arguments.keywords.is_empty()
        && let Some((array, numpy, iter)) = super::array_comprehension(
            checker,
            checker.semantic().current_expression_grandparent(),
            call.range(),
            arg,
        )
    {
        span = array.range();
        if !super::has_comment(checker, array) {
            let replacement = format!(
                "{}({}.asarray({}))",
                checker.slice(&*call.func),
                checker.slice(numpy),
                checker.slice(iter)
            );
            fix = Some(Fix::unsafe_edit(Edit::range_replacement(replacement, span)));
        }
    }
    checker.report_full(&RULE, RULE.severity, span, message, fix);
}

enum Kind {
    Qualified,
    Imported,
    Frozen,
    Percentile,
}

fn classify(checker: &Checker<'_>, call: &ExprCall, target: &str) -> Option<Kind> {
    let is_target = |expr: &Expr| matches!(expr, Expr::Name(n) if n.id.as_str() == target);
    let uses_target = |c: &ExprCall| {
        c.arguments
            .args
            .iter()
            .chain(c.arguments.keywords.iter().map(|kw| &kw.value))
            .any(|arg| any_over_expr(arg, is_target))
    };
    if let Expr::Attribute(attr) = &*call.func
        && let Expr::Call(frozen) = &*attr.value
    {
        return (distribution_method(attr.attr.as_str())
            && super::distribution_matches(checker, &attr.value, distribution)
            && uses_target(frozen))
        .then_some(Kind::Frozen);
    }
    let name = checker.semantic().resolve_qualified_name(&call.func)?;
    let qualified = match name.segments() {
        ["scipy", "special", func] if UFUNCS.binary_search(func).is_ok() => {
            call.func.is_attribute_expr()
        }
        ["scipy", "stats", dist, method] if distribution(dist) && distribution_method(method) => {
            matches!(&*call.func,Expr::Attribute(attr) if attr.value.is_attribute_expr())
        }
        ["scipy", "stats", "scoreatpercentile"] => {
            return (call.arguments.args.get(1).is_some_and(is_target)
                && checker.resolves_unambiguously_to_module(&call.func, "scipy"))
            .then_some(Kind::Percentile);
        }
        _ => return None,
    };
    if !checker.resolves_unambiguously_to_module(&call.func, "scipy") || !uses_target(call) {
        return None;
    }
    Some(if qualified {
        Kind::Qualified
    } else {
        Kind::Imported
    })
}

fn distribution_method(method: &str) -> bool {
    matches!(
        method,
        "pdf" | "logpdf" | "cdf" | "logcdf" | "sf" | "logsf" | "ppf" | "isf" | "pmf" | "logpmf"
    )
}

fn distribution(name: &str) -> bool {
    DISTRIBUTIONS.binary_search(&name).is_ok()
}

// Sorted for binary search. These are the functions and distributions covered by the spec.
const UFUNCS: &[&str] = &[
    "agm",
    "airy",
    "airye",
    "bdtr",
    "bdtrc",
    "bdtri",
    "bdtrik",
    "bdtrin",
    "bei",
    "beip",
    "ber",
    "berp",
    "besselpoly",
    "beta",
    "betainc",
    "betaincc",
    "betainccinv",
    "betaincinv",
    "betaln",
    "binom",
    "boxcox",
    "boxcox1p",
    "btdtria",
    "btdtrib",
    "cbrt",
    "chdtr",
    "chdtrc",
    "chdtri",
    "chdtriv",
    "chndtr",
    "chndtridf",
    "chndtrinc",
    "chndtrix",
    "cosdg",
    "cosm1",
    "cotdg",
    "dawsn",
    "digamma",
    "ellipe",
    "ellipeinc",
    "ellipj",
    "ellipk",
    "ellipkinc",
    "ellipkm1",
    "elliprc",
    "elliprd",
    "elliprf",
    "elliprg",
    "elliprj",
    "entr",
    "erf",
    "erfc",
    "erfcinv",
    "erfcx",
    "erfi",
    "erfinv",
    "eval_chebyc",
    "eval_chebys",
    "eval_chebyt",
    "eval_chebyu",
    "eval_gegenbauer",
    "eval_genlaguerre",
    "eval_hermite",
    "eval_hermitenorm",
    "eval_jacobi",
    "eval_laguerre",
    "eval_legendre",
    "eval_sh_chebyt",
    "eval_sh_chebyu",
    "eval_sh_jacobi",
    "eval_sh_legendre",
    "exp1",
    "exp10",
    "exp2",
    "expi",
    "expit",
    "expm1",
    "expn",
    "exprel",
    "fdtr",
    "fdtrc",
    "fdtri",
    "fdtridfd",
    "fresnel",
    "gamma",
    "gammainc",
    "gammaincc",
    "gammainccinv",
    "gammaincinv",
    "gammaln",
    "gammasgn",
    "gdtr",
    "gdtrc",
    "gdtria",
    "gdtrib",
    "gdtrix",
    "hankel1",
    "hankel1e",
    "hankel2",
    "hankel2e",
    "huber",
    "hyp0f1",
    "hyp1f1",
    "hyp2f1",
    "hyperu",
    "i0",
    "i0e",
    "i1",
    "i1e",
    "inv_boxcox",
    "inv_boxcox1p",
    "it2i0k0",
    "it2j0y0",
    "it2struve0",
    "itairy",
    "iti0k0",
    "itj0y0",
    "itmodstruve0",
    "itstruve0",
    "iv",
    "ive",
    "j0",
    "j1",
    "jn",
    "jv",
    "jve",
    "k0",
    "k0e",
    "k1",
    "k1e",
    "kei",
    "keip",
    "kelvin",
    "ker",
    "kerp",
    "kl_div",
    "kn",
    "kolmogi",
    "kolmogorov",
    "kv",
    "kve",
    "log1p",
    "log_expit",
    "log_ndtr",
    "log_wright_bessel",
    "loggamma",
    "logit",
    "lpmv",
    "mathieu_a",
    "mathieu_b",
    "mathieu_cem",
    "mathieu_modcem1",
    "mathieu_modcem2",
    "mathieu_modsem1",
    "mathieu_modsem2",
    "mathieu_sem",
    "modfresnelm",
    "modfresnelp",
    "modstruve",
    "nbdtr",
    "nbdtrc",
    "nbdtri",
    "nbdtrik",
    "nbdtrin",
    "ncfdtr",
    "ncfdtri",
    "ncfdtridfd",
    "ncfdtridfn",
    "ncfdtrinc",
    "nctdtr",
    "nctdtridf",
    "nctdtrinc",
    "nctdtrit",
    "ndtr",
    "ndtri",
    "ndtri_exp",
    "nrdtrimn",
    "nrdtrisd",
    "obl_ang1",
    "obl_ang1_cv",
    "obl_cv",
    "obl_rad1",
    "obl_rad1_cv",
    "obl_rad2",
    "obl_rad2_cv",
    "owens_t",
    "pbdv",
    "pbvv",
    "pbwa",
    "pdtr",
    "pdtrc",
    "pdtri",
    "pdtrik",
    "poch",
    "powm1",
    "pro_ang1",
    "pro_ang1_cv",
    "pro_cv",
    "pro_rad1",
    "pro_rad1_cv",
    "pro_rad2",
    "pro_rad2_cv",
    "pseudo_huber",
    "psi",
    "radian",
    "rel_entr",
    "rgamma",
    "round",
    "shichi",
    "sici",
    "sindg",
    "smirnov",
    "smirnovi",
    "spence",
    "stdtr",
    "stdtridf",
    "stdtrit",
    "struve",
    "tandg",
    "tklmbda",
    "voigt_profile",
    "wofz",
    "wright_bessel",
    "wrightomega",
    "xlog1py",
    "xlogy",
    "y0",
    "y1",
    "yn",
    "yv",
    "yve",
    "zetac",
];
const DISTRIBUTIONS: &[&str] = &[
    "alpha",
    "anglit",
    "arcsine",
    "argus",
    "bernoulli",
    "beta",
    "betabinom",
    "betanbinom",
    "betaprime",
    "binom",
    "boltzmann",
    "bradford",
    "burr",
    "burr12",
    "cauchy",
    "chi",
    "chi2",
    "cosine",
    "crystalball",
    "dgamma",
    "dlaplace",
    "dpareto_lognorm",
    "dweibull",
    "erlang",
    "expon",
    "exponnorm",
    "exponpow",
    "exponweib",
    "f",
    "fatiguelife",
    "fisk",
    "foldcauchy",
    "foldnorm",
    "gamma",
    "gausshyper",
    "genexpon",
    "genextreme",
    "gengamma",
    "genhalflogistic",
    "genhyperbolic",
    "geninvgauss",
    "genlogistic",
    "gennorm",
    "genpareto",
    "geom",
    "gibrat",
    "gompertz",
    "gumbel_l",
    "gumbel_r",
    "halfcauchy",
    "halfgennorm",
    "halflogistic",
    "halfnorm",
    "hypergeom",
    "hypsecant",
    "invgamma",
    "invgauss",
    "invweibull",
    "irwinhall",
    "jf_skew_t",
    "johnsonsb",
    "johnsonsu",
    "kappa3",
    "kappa4",
    "ksone",
    "kstwo",
    "kstwobign",
    "landau",
    "laplace",
    "laplace_asymmetric",
    "levy",
    "levy_l",
    "levy_stable",
    "loggamma",
    "logistic",
    "loglaplace",
    "lognorm",
    "logser",
    "loguniform",
    "lomax",
    "maxwell",
    "mielke",
    "moyal",
    "nakagami",
    "nbinom",
    "ncf",
    "nchypergeom_fisher",
    "nchypergeom_wallenius",
    "nct",
    "ncx2",
    "nhypergeom",
    "norm",
    "norminvgauss",
    "pareto",
    "pearson3",
    "planck",
    "poisson",
    "poisson_binom",
    "powerlaw",
    "powerlognorm",
    "powernorm",
    "randint",
    "rayleigh",
    "rdist",
    "recipinvgauss",
    "reciprocal",
    "rel_breitwigner",
    "rice",
    "semicircular",
    "skellam",
    "skewcauchy",
    "skewnorm",
    "studentized_range",
    "t",
    "trapezoid",
    "triang",
    "truncexpon",
    "truncnorm",
    "truncpareto",
    "truncweibull_min",
    "tukeylambda",
    "uniform",
    "vonmises",
    "vonmises_line",
    "wald",
    "weibull_max",
    "weibull_min",
    "wrapcauchy",
    "yulesimon",
    "zipf",
    "zipfian",
];
