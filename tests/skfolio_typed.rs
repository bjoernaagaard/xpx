#![cfg(feature = "typed")]

use std::path::Path;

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

fn variants(
    rule: &str,
    source: &str,
    expected: &[(&str, Option<Applicability>)],
) -> Vec<Diagnostic> {
    let diagnostics = reports(rule, source, CURRENT);
    let actual: Vec<_> = diagnostics
        .iter()
        .map(|d| (&source[d.range], d.fix.as_ref().map(Fix::applicability)))
        .collect();
    assert_eq!(actual, expected, "{rule}");
    diagnostics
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
P(x,w,annualized_factor=~n,annualization_factor=12)
P(x,w,annualized_factor=not n,annualization_factor=12)
";
    let rule = "deprecated-in-skfolio";
    let diags = variants(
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
U(k=1,sigma=x,norm=2)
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
            ("U(k=1,sigma=x,norm=2)", UNSAFE),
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
    let diags = variants(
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
    assert_eq!(diags[1].severity, Severity::Error);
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
    let diags = variants(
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
    assert_eq!(diags[4].severity, Severity::Warning);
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
            (bad, None),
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
        &[("G(m,grid,cv=w)", None)],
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
a = MeanRisk()
alias2: MeanRisk = a
alias2.fallback = other
cross_val_predict(a,x)
b = MeanRisk()
configure(b)
cross_val_predict(b,x)
"#;
    variants("skfolio", source, &[("p.annualized_factor", UNSAFE)]);
}

#[test]
fn public_exports_and_legacy_imports_match_skfolio_on_python_310() {
    let source = "from skfolio import Portfolio, MultiPeriodPortfolio, Population
from skfolio.optimization import BaseHierarchicalOptimization, HierarchicalRiskParity
from skfolio.optimization.convex import MeanRisk
from skfolio.datasets import load_sp500_dataset
Portfolio(x,w,annualized_factor=12)
MultiPeriodPortfolio([],annualized_factor=12)
Population().non_denominated_sort()
issubclass(HierarchicalRiskParity,BaseHierarchicalOptimization)
MeanRisk().partial_fit(x).predict(load_sp500_dataset())
MeanRisk().fit(x).predict(load_sp500_dataset())
";
    let diags = reports("skfolio", source, "python-version='3.10'");
    assert_eq!(
        diags
            .iter()
            .map(|d| d.location.line.get())
            .collect::<Vec<_>>(),
        [5, 6, 7, 8, 9, 10]
    );
    let source = "from skfolio.optimization.cluster.hierarchical import NestedClustersOptimization
from skfolio.optimization.cluster.hierarchical import HierarchicalRiskParity, NestedClustersOptimization
from skfolio.optimization.cluster import SchurComplementary, NestedClustersOptimization
";
    let diags = variants(
        "deprecated-in-skfolio",
        source,
        &[
            (
                "from skfolio.optimization.cluster.hierarchical import HierarchicalRiskParity, NestedClustersOptimization",
                None,
            ),
            (
                "from skfolio.optimization.cluster import SchurComplementary, NestedClustersOptimization",
                SAFE,
            ),
        ],
    );
    assert_eq!(diags[1].evidence.len(), 2);
}

#[test]
fn incompatible_arguments_keep_diagnostics_without_rewrites() {
    let source = "from skfolio.uncertainty_set import UncertaintySet as U
from skfolio.preprocessing import prices_to_returns
from sklearn.model_selection import train_test_split as split
U(k=1,sigma=x)
U(1,k=2,norm=2)
U(1,x,sigma=y,norm=2)
U(*args,k=1,norm=2)
U(sigma=x,norm=2,**opts)
r=prices_to_returns(p)
split(r,stratify=y)
split(r,shuffle=True,stratify=y)
split(r,stratify=None)
";
    variants(
        "removed-in-skfolio",
        source,
        &[
            ("U(k=1,sigma=x)", None),
            ("U(1,k=2,norm=2)", None),
            ("U(1,x,sigma=y,norm=2)", None),
            ("U(*args,k=1,norm=2)", None),
            ("U(sigma=x,norm=2,**opts)", None),
        ],
    );
    variants(
        "skfolio-shuffled-returns-split",
        source,
        &[
            ("split(r,stratify=y)", None),
            ("shuffle=True", None),
            ("split(r,stratify=None)", UNSAFE),
        ],
    );
}

#[test]
fn online_search_requires_incremental_moments_and_compatible_fallback() {
    let source = "from sklearn.model_selection import GridSearchCV as G
from skfolio.optimization import MeanRisk as M, EqualWeighted
from skfolio.prior import EmpiricalPrior as P
from skfolio.moments import EWMu, EWCovariance
from skfolio.model_selection import WalkForward
w=WalkForward(10,30,expand_train=True)
p=P(mu_estimator=EWMu(),covariance_estimator=EWCovariance())
G(M(prior_estimator=p),grid,cv=w)
G(M(prior_estimator=p,fallback='previous_weights'),grid,cv=w)
G(M(prior_estimator=p,fallback=EqualWeighted()),grid,cv=w)
G(M(prior_estimator=P(mu_estimator=EWMu())),grid,cv=w)
model=M(prior_estimator=p)
configure(p)
G(model,grid,cv=w)
";
    variants(
        "skfolio-grid-search-vs-online",
        source,
        &[
            ("G(M(prior_estimator=p),grid,cv=w)", UNSAFE),
            (
                "G(M(prior_estimator=p,fallback='previous_weights'),grid,cv=w)",
                UNSAFE,
            ),
            (
                "G(M(prior_estimator=p,fallback=EqualWeighted()),grid,cv=w)",
                None,
            ),
            (
                "G(M(prior_estimator=P(mu_estimator=EWMu())),grid,cv=w)",
                None,
            ),
            ("G(model,grid,cv=w)", None),
        ],
    );
}

#[test]
fn routing_requests_only_edit_inline_consumers_inside_an_enabled_context() {
    let source = "from sklearn import config_context, set_config
from skfolio.optimization import MeanRisk as M
from skfolio.prior import EmpiricalPrior as P
from skfolio.moments import ImpliedCovariance as C
cov=C()
prior=P(covariance_estimator=cov)
with config_context(enable_metadata_routing=True):
    M(prior_estimator=prior).fit(x,implied_vol=v)
    P(covariance_estimator=C()).fit(x,implied_vol=v)
P(covariance_estimator=C()).fit(x,implied_vol=v)
set_config(enable_metadata_routing=True)
set_config(enable_metadata_routing=False)
P(covariance_estimator=C()).fit(x,implied_vol=v)
";
    let inline = "P(covariance_estimator=C()).fit(x,implied_vol=v)";
    let diags = variants(
        "skfolio-metadata-routing-setup",
        source,
        &[
            ("M(prior_estimator=prior).fit(x,implied_vol=v)", None),
            (inline, UNSAFE),
            (inline, None),
            (inline, None),
        ],
    );
    assert_eq!(&source[diags[0].evidence[1].range], "C");
    let valid_cases = [
        "from sklearn import set_config
from skfolio.optimization import MeanRisk
from skfolio.prior import EmpiricalPrior
from skfolio.moments import ImpliedCovariance
set_config(enable_metadata_routing=True)
def fit(X, v):
    model = MeanRisk(prior_estimator=EmpiricalPrior(
        covariance_estimator=ImpliedCovariance().set_fit_request(implied_vol=True)))
    return model.fit(X, implied_vol=v)
",
        "from sklearn import set_config
from skfolio.optimization import MeanRisk
from skfolio.prior import EmpiricalPrior
from skfolio.moments import ImpliedCovariance
if __name__ == '__main__':
    set_config(enable_metadata_routing=True)
    model = MeanRisk(prior_estimator=EmpiricalPrior(
        covariance_estimator=ImpliedCovariance().set_fit_request(implied_vol=True)))
    model.fit(X, implied_vol=v)
",
        "from sklearn import config_context
from skfolio.optimization import MeanRisk
from skfolio.prior import EmpiricalPrior
from skfolio.moments import ImpliedCovariance
def fit(X, v):
    model = MeanRisk(prior_estimator=EmpiricalPrior(
        covariance_estimator=ImpliedCovariance().set_fit_request(implied_vol=True)))
    return model.fit(X, implied_vol=v)
with config_context(enable_metadata_routing=True):
    fit(X, v)
",
    ];
    for valid in valid_cases {
        assert!(
            reports("skfolio-metadata-routing-setup", valid, CURRENT).is_empty(),
            "{valid}"
        );
    }
}

#[test]
fn preserve_walrus_parentheses_and_multiline_selectors() {
    let source = "from skfolio.prior import TimeSeriesFactorModel
from skfolio.optimization import MeanRisk
from skfolio import pre_selection
from sklearn.model_selection import train_test_split
p=TimeSeriesFactorModel()
MeanRisk(prior_estimator=p).fit(x,y := f())
train,test=train_test_split((pre_selection
    .DropCorrelated()).fit_transform(x))
";
    let diags = reports("skfolio-factor-model-class", source, CURRENT);
    let (fixed, count) = apply_fixes(source, &diags, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("factors=(y := f())"), "{fixed}");
    assert!(reports("skfolio-factor-model-class", &fixed, CURRENT).is_empty());
    variants(
        "skfolio-preselection-before-split",
        source,
        &[(
            "train_test_split((pre_selection\n    .DropCorrelated()).fit_transform(x))",
            None,
        )],
    );
}

#[test]
fn failure_guards_cover_tuple_and_boolean_tests_without_partial_fixes() {
    let rule = "skfolio-unchecked-failed-portfolio";
    let imports =
        "from skfolio import FailedPortfolio\nfrom skfolio.optimization import MeanRisk as M";
    for test in [
        "isinstance(book, (FailedPortfolio, list))",
        "isinstance(book, FailedPortfolio) or bad",
    ] {
        let source = format!(
            "{imports}\nbook=M(raise_on_failure=False).predict(x)\nif {test}: raise ValueError\nbook.weights\n"
        );
        assert!(reports(rule, &source, CURRENT).is_empty());
    }
    let source = format!(
        "{imports}
def batch():
    a=M(raise_on_failure=False).predict(x)
    b=M(raise_on_failure=False).predict(y)
    return a.weights, b.weights

def same_statement():
    return (book := M(raise_on_failure=False).predict(x)) and book.weights
"
    );
    let diags = reports(rule, &source, CURRENT);
    assert_eq!(
        diags.iter().map(|d| &source[d.range]).collect::<Vec<_>>(),
        ["a.weights", "b.weights"]
    );
    assert!(diags.iter().all(|d| d.fix.is_none()));
}
