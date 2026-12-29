//! Names that `SciPy` removed, by module, with the replacement that each one has.

use ruff_diagnostics::Applicability::{self, Safe, Unsafe};

use super::numpy_reexports::{NON_FUNCTIONS, NUMPY_FUNCTIONS, SCIMATH, UNVERIFIED};

#[derive(Clone, Copy)]
pub(super) enum Change {
    /// The same module holds the function under a new name.
    Renamed {
        new: &'static str,
        safety: Applicability,
    },
    /// A submodule holds the function under the same name.
    Moved {
        submodule: &'static str,
        safety: Applicability,
        since: Option<&'static str>,
    },
    /// `new` replaces the name below the same module. A dotted `new` cannot be imported by name.
    Replaced {
        hint: &'static str,
        new: &'static str,
    },
    /// A sibling of the old module holds the replacement, as in `scipy.special` for `scipy.misc`.
    Sibling {
        hint: &'static str,
        module: &'static str,
        new: &'static str,
    },
    /// `np<namespace>.<name>` replaces the function.
    Numpy {
        hint: &'static str,
        namespace: &'static str,
    },
    /// The `scipy` namespace held a `NumPy` name.
    Reexported {
        safety: Applicability,
        since: Option<&'static str>,
    },
    /// No replacement takes the same arguments.
    Manual(&'static str),
}

use Change::{Manual, Moved, Numpy, Reexported, Renamed, Replaced, Sibling};

const NO_PUBLIC_FUNCTION: &str = "SciPy 1.18.1 has no public function of that name.";
const COMB: &str = "Write scipy.special.comb.";
const FACTORIAL: &str = "Write scipy.special.factorial.";
const FACTORIAL2: &str = "Write scipy.special.factorial2.";
const FACE: &str = "Write scipy.datasets.face, which needs the pooch package.";
const PADE: &str = "Write mpmath.pade, since scipy.interpolate.pade is deprecated too.";
const DERIVATIVE: &str = "Write scipy.differentiate.derivative, which takes different arguments.";

/// Look up `name` in the module at `path`, which excludes the leading `scipy`.
pub(super) fn removed_member(path: &[&str], name: &str) -> Option<Change> {
    match path {
        [] => scipy_namespace(name),
        ["integrate"] => integrate(name),
        ["interpolate"] => (name == "interp2d").then_some(Manual(
            "On a regular grid write RegularGridInterpolator or RectBivariateSpline, and for \
             scattered points LinearNDInterpolator or CloughTocher2DInterpolator.",
        )),
        ["linalg"] => linalg(name),
        ["misc"] => Some(misc(name)),
        ["ndimage"] => (name == "imread").then_some(Manual(NO_PUBLIC_FUNCTION)),
        ["optimize"] => {
            (name == "anneal").then_some(Manual("Write scipy.optimize.dual_annealing."))
        }
        ["signal"] => signal(name),
        ["sparse"] => sparse(name),
        ["spatial", "distance"] => (name == "wminkowski").then_some(Manual(
            "Write scipy.spatial.distance.minkowski with the weights as w=.",
        )),
        ["special"] => special(name),
        ["stats"] => stats(name),
        _ => None,
    }
}

fn scipy_namespace(name: &str) -> Option<Change> {
    Some(match name {
        "comb" => Replaced {
            hint: COMB,
            new: "special.comb",
        },
        "factorial" => Replaced {
            hint: FACTORIAL,
            new: "special.factorial",
        },
        "factorial2" => Replaced {
            hint: FACTORIAL2,
            new: "special.factorial2",
        },
        "face" => Replaced {
            hint: FACE,
            new: "datasets.face",
        },
        "derivative" => Manual(DERIVATIVE),
        "pade" => Manual(PADE),
        "lena" => Manual(NO_PUBLIC_FUNCTION),
        // SciPy 1.4 wrapped callable NumPy exports except classes in _deprecated.
        _ if NUMPY_FUNCTIONS.binary_search(&name).is_ok() => Reexported {
            safety: Safe,
            since: Some("1.4"),
        },
        _ if NON_FUNCTIONS.binary_search(&name).is_ok() => Reexported {
            safety: Safe,
            since: Some("1.12"),
        },
        _ if SCIMATH.binary_search(&name).is_ok() => Reexported {
            safety: Unsafe,
            since: Some("1.4"),
        },
        _ if UNVERIFIED.binary_search(&name).is_ok() => Reexported {
            safety: Unsafe,
            since: None,
        },
        _ => return None,
    })
}

fn integrate(name: &str) -> Option<Change> {
    let new = match name {
        "cumtrapz" => "cumulative_trapezoid",
        // Only a direct call lets us verify SciPy 1.14's keyword-only x.
        "simps" => {
            return Some(Renamed {
                new: "simpson",
                safety: Unsafe,
            });
        }
        "trapz" => "trapezoid",
        "quadrature" => {
            return Some(Manual(
                "Write scipy.integrate.quad, or scipy.integrate.fixed_quad for a fixed order \
                 Gaussian rule.",
            ));
        }
        "romberg" => {
            return Some(Manual(
                "Write scipy.integrate.quad, or scipy.integrate.romb on samples.",
            ));
        }
        _ => return None,
    };
    Some(Renamed { new, safety: Safe })
}

fn linalg(name: &str) -> Option<Change> {
    let hint = match name {
        "pinv2" => {
            return Some(Renamed {
                new: "pinv",
                safety: Unsafe,
            });
        }
        "expm2" | "expm3" => {
            return Some(Replaced {
                hint: "Write scipy.linalg.expm.",
                new: "expm",
            });
        }
        "slogdet" => {
            return Some(Numpy {
                hint: "Write np.linalg.slogdet.",
                namespace: ".linalg",
            });
        }
        "calc_lwork" | "flinalg" => return Some(Manual(NO_PUBLIC_FUNCTION)),
        "kron" => "Write np.kron.",
        "tri" => "Write np.tri.",
        "tril" => "Write np.tril.",
        "triu" => "Write np.triu.",
        _ => return None,
    };
    Some(Numpy {
        hint,
        namespace: "",
    })
}

// Every name of scipy.misc is gone.
fn misc(name: &str) -> Change {
    let (hint, module, new) = match name {
        "comb" => (COMB, "special", "comb"),
        "factorial" => (FACTORIAL, "special", "factorial"),
        "factorial2" => (FACTORIAL2, "special", "factorial2"),
        "factorialk" => ("Write scipy.special.factorialk.", "special", "factorialk"),
        "logsumexp" => ("Write scipy.special.logsumexp.", "special", "logsumexp"),
        "ascent" => (
            "Write scipy.datasets.ascent, which needs the pooch package.",
            "datasets",
            "ascent",
        ),
        "electrocardiogram" => (
            "Write scipy.datasets.electrocardiogram, which needs the pooch package.",
            "datasets",
            "electrocardiogram",
        ),
        "face" => (FACE, "datasets", "face"),
        "derivative" => return Manual(DERIVATIVE),
        "pade" => return Manual(PADE),
        _ => return Manual(NO_PUBLIC_FUNCTION),
    };
    Sibling { hint, module, new }
}

fn signal(name: &str) -> Option<Change> {
    let (hint, new) = match name {
        "barthann" | "bartlett" | "blackman" | "blackmanharris" | "bohman" | "boxcar"
        | "chebwin" | "cosine" | "exponential" | "flattop" | "gaussian" | "general_gaussian"
        | "hamming" | "hann" | "kaiser" | "nuttall" | "parzen" | "triang" | "tukey" => {
            return Some(Moved {
                submodule: "windows",
                safety: Safe,
                // Documented since 1.1; runtime warnings started in 1.11.
                since: Some("1.1"),
            });
        }
        "dpss"
        | "general_cosine"
        | "general_hamming"
        | "kaiser_bessel_derived"
        | "lanczos"
        | "taylor" => {
            return Some(Moved {
                submodule: "windows",
                safety: Unsafe,
                since: None,
            });
        }
        "bspline" | "cascade" | "cmplx_sort" | "cubic" | "cwt" | "daub" | "morlet" | "morlet2"
        | "qmf" | "quadratic" | "ricker" => return Some(Manual(NO_PUBLIC_FUNCTION)),
        "impulse2" => ("Write scipy.signal.impulse.", "impulse"),
        "lsim2" => (
            "Write scipy.signal.lsim, which simulates a continuous time linear system.",
            "lsim",
        ),
        "step2" => ("Write scipy.signal.step.", "step"),
        _ => return None,
    };
    Some(Replaced { hint, new })
}

fn sparse(name: &str) -> Option<Change> {
    match name {
        "speye" => Some(Renamed {
            new: "eye",
            safety: Unsafe,
        }),
        "cs_graph_components" => Some(Replaced {
            hint: "Write scipy.sparse.csgraph.connected_components.",
            new: "csgraph.connected_components",
        }),
        _ => None,
    }
}

fn special(name: &str) -> Option<Change> {
    Some(Manual(match name {
        "btdtr" => {
            return Some(Replaced {
                hint: "Write scipy.special.betainc.",
                new: "betainc",
            });
        }
        "btdtri" => {
            return Some(Replaced {
                hint: "Write scipy.special.betaincinv.",
                new: "betaincinv",
            });
        }
        "clpmn" | "lpmn" => "Write scipy.special.assoc_legendre_p_all.",
        "lpn" => "Write scipy.special.legendre_p_all.",
        "errprint" => "Write scipy.special.seterr.",
        "sph_harm" => {
            "Write scipy.special.sph_harm_y(n, m, theta, phi), which takes the degree first and \
             the polar angle before the azimuth."
        }
        "sph_inkn" => "Write scipy.special.spherical_in and spherical_kn.",
        "sph_in" => "Write scipy.special.spherical_in.",
        "sph_jnyn" => "Write scipy.special.spherical_jn and spherical_yn.",
        "sph_jn" => "Write scipy.special.spherical_jn.",
        "sph_kn" => "Write scipy.special.spherical_kn.",
        "sph_yn" => "Write scipy.special.spherical_yn.",
        "bessel_diff_formula" | "hyp1f2" | "hyp2f0" | "hyp3f0" => NO_PUBLIC_FUNCTION,
        _ => return None,
    }))
}

fn stats(name: &str) -> Option<Change> {
    Some(match name {
        "gilbrat" => Renamed {
            new: "gibrat",
            safety: Unsafe,
        },
        "median_absolute_deviation" => Renamed {
            new: "median_abs_deviation",
            safety: Unsafe,
        },
        "find_repeats" | "kendalltau_seasonal" => Moved {
            submodule: "mstats",
            safety: Unsafe,
            since: (name == "find_repeats").then_some("1.15"),
        },
        "chisqprob" => Replaced {
            hint: "Write scipy.stats.chi2.sf.",
            new: "chi2.sf",
        },
        "betai" => Sibling {
            hint: "Write scipy.special.betainc.",
            module: "special",
            new: "betainc",
        },
        "erfc" => Sibling {
            hint: "Write scipy.special.erfc.",
            module: "special",
            new: "erfc",
        },
        "NumericalInverseHermite" => Manual(
            "Import NumericalInverseHermite from scipy.stats.sampling, which import scipy.stats \
             does not load.",
        ),
        "rvs_ratio_uniforms" => Manual("Import RatioUniforms from scipy.stats.sampling."),
        "histogram" => Manual("Write np.histogram."),
        "nanmean" => Manual("Write np.nanmean."),
        "nanmedian" => Manual("Write np.nanmedian."),
        "nanstd" => Manual("Write np.nanstd."),
        "binom_test" => Manual("Write scipy.stats.binomtest(...).pvalue."),
        "fastsort" | "fprob" | "frechet_l" | "frechet_r" | "histogram2" | "itemfreq" | "ksprob"
        | "pdf_moments" | "pdfapprox" | "pdffit" | "signaltonoise" | "square_of_sums" | "ss"
        | "threshold" | "zprob" => Manual(NO_PUBLIC_FUNCTION),
        _ => return None,
    })
}
