#![cfg(feature = "typed")]

use std::path::Path;
use std::process::Command;

use ruff_diagnostics::{Applicability, Fix};
use xpx::config::Config;
use xpx::diagnostic::{Diagnostic, Fact, apply_fixes};
use xpx::registry::{RuleSet, Severity};
use xpx::types::{TypeUncertainty, check_source_hermetic};

fn reports(rule: &str, source: &str, config: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[rule.to_string()], &[]).unwrap();
    let config = Config::parse_xpx_toml(config, Path::new("/proj"), None).unwrap();
    let result = check_source_hermetic(source, Path::new("portfolio.py"), &rules, &config);
    assert!(result.io_error.is_none(), "{:?}", result.io_error);
    assert!(
        result.syntax_error.is_none(),
        "{:?}\n{source}",
        result.syntax_error
    );
    for report in &result.diagnostics {
        assert!(!report.evidence.is_empty(), "{report:?}");
        for evidence in &report.evidence {
            assert_ne!(&source[evidence.range], "");
            let Fact::Type(proof) = &evidence.fact else {
                panic!("missing type: {report:?}")
            };
            assert!(proof.matched && proof.uncertainty == TypeUncertainty::None);
            assert!(proof.display_summary.is_some());
        }
    }
    result.diagnostics
}

const CURRENT: &str = "[library-versions]\nskfolio = '>=1.14.4'";
const SAFE: Option<Applicability> = Some(Applicability::Safe);
const UNSAFE: Option<Applicability> = Some(Applicability::Unsafe);

fn variants(rule: &str, source: &str, expected: &[(&str, Option<Applicability>)]) {
    let diagnostics = reports(rule, source, CURRENT);
    let actual: Vec<_> = diagnostics
        .iter()
        .map(|d| (&source[d.range], d.fix.as_ref().map(Fix::applicability)))
        .collect();
    assert_eq!(actual, expected, "{rule}");
    for report in &diagnostics {
        let (fixed, _) = apply_fixes(source, std::slice::from_ref(report), true);
        if report.fix.is_some() {
            assert_ne!(fixed, source, "{report:?}");
            assert!(ruff_python_parser::parse_module(&fixed).is_ok(), "{fixed}");
        }
    }
}

#[test]
fn deprecations_preserve_mixed_imports_and_only_promote_eligible_edits() {
    let source = "from skfolio.optimization.cluster import HierarchicalRiskParity as HRP
from skfolio.optimization.cluster.hierarchical import SchurComplementary as Schur, BaseHierarchicalOptimization as Base
from skfolio.portfolio import Portfolio as P, MultiPeriodPortfolio as MP
from skfolio.moments import ImpliedCovariance
from skfolio.population import Population
from skfolio.utils import sorting
from skfolio.utils.sorting import non_denominated_sort
P(x,w,annualized_factor=12)
MP([],annualized_factor=n)
ImpliedCovariance(annualized_factor=1)
P(x,w,annualized_factor=1,annualization_factor=2)
p = MP([])
p.annualized_factor
sorting.non_denominated_sort(x)
non_denominated_sort(x)
Population().non_denominated_sort()
P(x,w,annualized_factor=None)
MP(a,b,c,d,e,annualized_factor=n)
P(x,w,annualized_factor=1,**kw)
";
    let rule = "deprecated-in-skfolio";
    variants(
        rule,
        source,
        &[
            (
                "from skfolio.optimization.cluster import HierarchicalRiskParity as HRP",
                SAFE,
            ),
            (
                "from skfolio.optimization.cluster.hierarchical import SchurComplementary as Schur, BaseHierarchicalOptimization as Base",
                UNSAFE,
            ),
            ("annualized_factor=12", SAFE),
            ("annualized_factor=n", SAFE),
            ("annualized_factor=1", SAFE),
            ("P(x,w,annualized_factor=1,annualization_factor=2)", UNSAFE),
            ("p.annualized_factor", SAFE),
            ("sorting.non_denominated_sort(x)", SAFE),
            ("non_denominated_sort(x)", None),
            ("Population().non_denominated_sort()", SAFE),
        ],
    );
    let diags = reports(rule, source, CURRENT);
    assert_eq!(diags[5].severity, Severity::Error);
    let (fixed, count) = apply_fixes(source, &diags, false);
    assert_eq!(count, 7);
    assert_eq!(reports(rule, &fixed, CURRENT).len(), 3);
    for config in [
        "",
        "[library-versions]\nskfolio='>=1.0'",
        "[library-versions]\nskfolio='>=1,<2'",
    ] {
        let found = reports(rule, source, config);
        assert_eq!(found.len(), 10);
        assert!(found.iter().all(|d| {
            d.fix
                .as_ref()
                .is_none_or(|f| f.applicability() == Applicability::Unsafe)
        }));
    }
    assert!(reports(rule, source, "[library-versions]\nskfolio='<1.14.4'").is_empty());
}

#[test]
fn removals_keep_comments_and_avoid_duplicate_keywords() {
    let source = "from skfolio.moments import EWMu
from skfolio.uncertainty_set import UncertaintySet as U
from skfolio.model_selection import WalkForward as W
EWMu(alpha=.1)
W(1,2,expend_train=True)
W(1,2,expand_train=True,expend_train=False)
U(k=1,sigma=x)
U(k=1,radius=2)
u=U()
u.k
u.sigma
try:
    u.k
except AttributeError:
    pass
";
    variants(
        "removed-in-skfolio",
        source,
        &[
            ("EWMu(alpha=.1)", None),
            ("expend_train=True", UNSAFE),
            ("W(1,2,expand_train=True,expend_train=False)", None),
            ("U(k=1,sigma=x)", UNSAFE),
            ("U(k=1,radius=2)", None),
            ("u.k", UNSAFE),
            ("u.sigma", UNSAFE),
        ],
    );
    assert!(
        reports(
            "removed-in-skfolio",
            source,
            "[library-versions]\nskfolio='<1'"
        )
        .is_empty()
    );
    assert_eq!(
        reports(
            "removed-in-skfolio",
            source,
            "[library-versions]\nskfolio='>=0.9'"
        )
        .len(),
        7
    );
}

#[test]
fn migration_of_bases_seriation_and_factor_inputs() {
    let source = "from skfolio.optimization import HierarchicalRiskParity as HRP, BaseOptimization
from skfolio.optimization.cluster import BaseHierarchicalOptimization as Old
from skfolio.seriation import HierarchicalSeriation
class Custom(Old): pass
issubclass(HRP,Old)
HRP(hierarchical_clustering_estimator=c)
HRP(hierarchical_clustering_estimator=c,seriation_estimator=s)
HRP().fit(x).hierarchical_clustering_estimator_
HRP(seriation_estimator=s).hierarchical_clustering_estimator_
";
    variants(
        "skfolio-base-hierarchical-check",
        source,
        &[("Old", UNSAFE), ("issubclass(HRP,Old)", None)],
    );
    let rule = "skfolio-hierarchical-seriation";
    variants(
        rule,
        source,
        &[
            ("hierarchical_clustering_estimator=c", UNSAFE),
            (
                "HRP(hierarchical_clustering_estimator=c,seriation_estimator=s)",
                UNSAFE,
            ),
            ("HRP().fit(x).hierarchical_clustering_estimator_", SAFE),
            (
                "HRP(seriation_estimator=s).hierarchical_clustering_estimator_",
                UNSAFE,
            ),
        ],
    );
    assert_eq!(reports(rule, source, CURRENT)[1].severity, Severity::Error);
    assert_eq!(
        reports(rule, source, "")[2]
            .fix
            .as_ref()
            .unwrap()
            .applicability(),
        Applicability::Unsafe
    );
    let source = "from skfolio.prior import FactorModel as F, TimeSeriesFactorModel as T
from skfolio.optimization import MeanRisk as M
M(prior_estimator=F())
M(prior_estimator=F(a))
T().fit(x,(y))
T().fit(x,y,z)
m=M(prior_estimator=T())
m.fit(x,y)
m.fit(x,y,other=1)
m.fit(x,None)
m.fit(x,factors=y)
m.fit(x,y,**kwargs)
";
    variants(
        "skfolio-factor-model-class",
        source,
        &[
            ("prior_estimator=F()", UNSAFE),
            ("prior_estimator=F(a)", None),
            ("T().fit(x,(y))", UNSAFE),
            ("T().fit(x,y,z)", None),
            ("m.fit(x,y)", UNSAFE),
            ("m.fit(x,y,other=1)", None),
        ],
    );
}

#[test]
fn panel_types_and_metadata_consumers() {
    let source = "from skfolio.containers import Field3D as D, FieldCategorical as C, AssetPanel, InactivePolicy
from skfolio.datasets import load_ftse100_dataset as load
from skfolio.prior import CharacteristicsFactorModel as Model
C(inactive_policy=InactivePolicy.ZERO)
D(inactive_policy='zero')
C(inactive_policy='ignore')
D(inactive_policy='other')
AssetPanel({'x':[[0]]},active_mask=mask)
Model().partial_fit(characteristics=load())
C(inactive_policy='zero')
C(inactive_policy=InactivePolicy.MISSING)
";
    let rule = "skfolio-panel-inactive-policy";
    variants(
        rule,
        source,
        &[
            ("inactive_policy=InactivePolicy.ZERO", UNSAFE),
            ("inactive_policy='zero'", UNSAFE),
            ("inactive_policy='ignore'", UNSAFE),
            ("D(inactive_policy='other')", None),
            ("AssetPanel({'x':[[0]]},active_mask=mask)", None),
            ("Model().partial_fit(characteristics=load())", None),
            ("C(inactive_policy='zero')", None),
        ],
    );
    assert_eq!(
        reports(rule, source, CURRENT)[4].severity,
        Severity::Warning
    );
    let rule = "skfolio-metadata-routing-setup";
    let code = "from skfolio.prior import EmpiricalPrior as P
from skfolio.moments import ImpliedCovariance as C
P(covariance_estimator=C()).fit(x,implied_vol=v)
P(covariance_estimator=C().set_fit_request(implied_vol=True)).fit(x,implied_vol=v)
";
    let bad = "P(covariance_estimator=C()).fit(x,implied_vol=v)";
    variants(
        rule,
        code,
        &[
            (bad, UNSAFE),
            (
                "P(covariance_estimator=C().set_fit_request(implied_vol=True)).fit(x,implied_vol=v)",
                None,
            ),
        ],
    );
    variants(
        rule,
        &format!(
            "from sklearn import set_config as enable\nenable(enable_metadata_routing=True)\n{code}"
        ),
        &[(bad, UNSAFE)],
    );
}

#[test]
fn prices_conversions_and_validation_inputs() {
    let source = "from skfolio.datasets import load_nasdaq_dataset as load
from skfolio.preprocessing import prices_to_returns
from skfolio.optimization import EqualWeighted as E
from skfolio.model_selection import cross_val_predict, WalkForward
from skfolio.pre_selection import SelectComplete as S
from sklearn.model_selection import train_test_split as split, KFold, ShuffleSplit, cross_val_predict as predict
p=load()
r=prices_to_returns(p,log_returns=True)
E().fit(X=p)
E().predict(prices_to_returns(p,log_returns=True))
E().partial_fit(r)
split(r,shuffle=True)
split(r)
split(r, # keep\n)
KFold(shuffle=True).split(r)
cross_val_predict(E(),r,cv=ShuffleSplit())
split(r,shuffle=False)
split(r,**options)
train,test=split(S().fit_transform(x))
cross_val_predict(E(),S().fit_transform(x))
predict(E(),r,cv=WalkForward(1,2))
predict(E(),r,method='predict')
predict(E(),r,method='transform')
";
    variants("skfolio-prices-not-returns", source, &[("p", UNSAFE)]);
    variants(
        "skfolio-log-returns-in-optimizer",
        source,
        &[("log_returns=True", UNSAFE), ("E().partial_fit(r)", None)],
    );
    variants(
        "skfolio-shuffled-returns-split",
        source,
        &[
            ("shuffle=True", UNSAFE),
            ("split(r)", UNSAFE),
            ("split(r, # keep\n)", None),
            ("KFold(shuffle=True).split(r)", None),
            ("cross_val_predict(E(),r,cv=ShuffleSplit())", None),
        ],
    );
    variants(
        "skfolio-preselection-before-split",
        source,
        &[
            ("split(S().fit_transform(x))", UNSAFE),
            ("cross_val_predict(E(),S().fit_transform(x))", UNSAFE),
        ],
    );
    variants(
        "skfolio-sklearn-cross-val-predict",
        source,
        &[
            ("predict(E(),r,cv=WalkForward(1,2))", UNSAFE),
            ("predict(E(),r,method='predict')", UNSAFE),
        ],
    );
}

#[test]
fn grid_search_and_fallback_require_proven_configuration() {
    let source = "from skfolio.optimization import MeanRisk as M
from sklearn.model_selection import GridSearchCV as G
from skfolio.model_selection import WalkForward as W, OnlineRandomizedSearch as Search, cross_val_predict as cv
w=W(10,30,expand_train=True)
m=M()
G(m,grid,cv=w)
G(M(),grid)
Search(estimator=M(fallback=None),param_distributions=grid)
cv(m,x)
cv(M(raise_on_failure=False),x)
cv(M(**kwargs),x)
";
    variants(
        "skfolio-grid-search-vs-online",
        source,
        &[("G(m,grid,cv=w)", UNSAFE)],
    );
    variants(
        "skfolio-missing-fallback-in-cv",
        source,
        &[
            ("G(m,grid,cv=w)", None),
            ("M()", UNSAFE),
            ("M(fallback=None)", UNSAFE),
            ("cv(m,x)", None),
        ],
    );
    let rule = "skfolio-missing-fallback-in-cv";
    let nested = "from skfolio.model_selection import cross_val_predict as cv\nfrom skfolio.optimization import MeanRisk as M\nf\"{cv(M(),x)}\"\n";
    assert!(
        reports(rule, nested, "python-version='3.11'")[0]
            .fix
            .is_none()
    );
    let (fixed, count) = apply_fixes(
        nested,
        &reports(rule, nested, "python-version='3.12'"),
        true,
    );
    assert_eq!(count, 1);
    assert!(fixed.contains("fallback=\"previous_weights\""));
}

#[test]
fn portfolio_accounting_and_failures() {
    let source =
        "from skfolio.portfolio import Portfolio as P, MultiPeriodPortfolio as MP, FailedPortfolio
from skfolio.optimization import MeanRisk as M
P(weight_drift=True,compounded=False)
P(weight_drift=True)
P(weight_drift=True, # keep\n)
MP([P(weight_drift=True,compounded=True)],compounded=False)
MP(portfolios=[P(weight_drift=True,compounded=True)])
MP([P(weight_drift=True,compounded=True)], # keep\n)
P(weight_drift=True,**kw)
book=M(raise_on_failure=False).predict(x)
score=book.sharpe_ratio
";
    variants(
        "skfolio-weight-drift-uncompounded",
        source,
        &[
            ("compounded=False", UNSAFE),
            ("P(weight_drift=True)", UNSAFE),
            ("P(weight_drift=True, # keep\n)", None),
            ("compounded=False", UNSAFE),
            (
                "MP(portfolios=[P(weight_drift=True,compounded=True)])",
                UNSAFE,
            ),
            ("MP([P(weight_drift=True,compounded=True)], # keep\n)", None),
        ],
    );
    variants(
        "skfolio-unchecked-failed-portfolio",
        source,
        &[("book.sharpe_ratio", UNSAFE)],
    );
}

#[test]
fn shadowed_unknown_ambiguous_and_mutated_inputs_are_not_proofs() {
    let source = "from skfolio.optimization import MeanRisk as M
from skfolio.model_selection import cross_val_predict as cv, WalkForward
from skfolio.datasets import load_sp500_dataset
from skfolio.portfolio import Portfolio
from sklearn.model_selection import GridSearchCV

def unknown(model, flag, Portfolio):
    Portfolio(annualized_factor=1)
    model.fit(load_sp500_dataset())
    selected = M() if flag else model
    cv(selected,x)
    if flag:
        m = M()
    else:
        m = model
    cv(m,x)

def changed():
    model = M()
    model.set_params(fallback=other)
    cv(model,x)
    walk = WalkForward(2,5,expand_train=True)
    walk.expand_train = False
    GridSearchCV(model,grid,cv=walk)
    prices = load_sp500_dataset()
    prices.iloc[:] = returns
    M().fit(prices)
    shared = second = Portfolio()
    second.annualized_factor = 12
    print(shared.annualized_factor)
    maybe = alias = M()
    alias.fallback = other
    cv(maybe,x)
    estimator = M()
    for data in datasets:
        cv(estimator,data)
        estimator.set_params(fallback=other)
    if condition:
        possible = M()
    cv(possible,x)
    p = Portfolio()
    p.annualized_factor = 1
    return p.annualized_factor
";
    let actual = reports("skfolio", source, CURRENT);
    assert!(actual.is_empty(), "{actual:?}");
}

#[test]
fn debug_fields_and_overwritten_apis_do_not_get_safe_edits() {
    let source = r#"import skfolio.portfolio as pt
from skfolio.utils import sorting
from skfolio.population import Population
from skfolio.optimization import MeanRisk
from skfolio.datasets import load_sp500_dataset
from skfolio.model_selection import cross_val_predict

p = pt.Portfolio()
f"{p.annualized_factor=}"
pt.Portfolio = int
pt.Portfolio(annualized_factor=12)
sorting.non_denominated_sort = sum
sorting.non_denominated_sort(x)
Population.non_denominated_sort = other
Population().non_denominated_sort()
model = MeanRisk()
model.fit = other
model.fit(load_sp500_dataset())
other_model = MeanRisk()
alias = other_model
alias.fallback = other
cross_val_predict(other_model,x)
"#;
    variants("skfolio", source, &[("p.annualized_factor", UNSAFE)]);
}

#[test]
fn typed_evidence_is_identical_across_worker_counts() {
    let run = |jobs: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_xpx"))
            .args([
                "check",
                "--no-config",
                "--format",
                "json",
                "--jobs",
                jobs,
                "--select",
                "skfolio",
                "tests/fixtures/curated/samples/skfolio",
            ])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        output.stdout
    };
    let serial = run("1");
    assert_eq!(serial, run("4"));
    let json: serde_json::Value = serde_json::from_slice(&serial).unwrap();
    for rule in xpx::rules::skfolio::TYPED_RULES {
        let row = json
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["rule"] == rule.id)
            .unwrap();
        assert_eq!(row["evidence"][0]["kind"], "type");
    }
}
