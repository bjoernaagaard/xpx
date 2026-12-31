"""SciPy frozen distributions built for a single evaluation, next to direct calls.

A line that xpd reports ends with a comment that names the rule. Each function returns what the
code computes.
"""

from scipy import stats
from scipy.stats import f


def one_shot_evaluations(a: int, b: int, df: int, x: float, p: float, nu: float):
    f_tail = f(a, b).sf(x)  # xpd: single-use-frozen
    chi_tail = stats.chi2(df).sf(x)  # xpd: single-use-frozen
    t_quantile = stats.t(5).ppf(p)  # xpd: single-use-frozen
    gen_var = stats.gennorm(nu).var()  # xpd: single-use-frozen
    gen_kw_var = stats.gennorm(beta=nu).var()  # xpd: single-use-frozen
    return f_tail, chi_tail, t_quantile, gen_var, gen_kw_var


def direct_and_reused(a: int, b: int, df: int, x: float, p: float, nu: float):
    f_tail = f.sf(x, a, b)
    chi_tail = stats.chi2.sf(x, df)
    t_quantile = stats.t.ppf(p, 5)
    gen_var = stats.gennorm.var(nu)
    gen_kw_var = stats.gennorm.var(beta=nu)
    rv = stats.t(5)
    reused = rv.ppf(p)
    return f_tail, chi_tail, t_quantile, gen_var, gen_kw_var, reused
