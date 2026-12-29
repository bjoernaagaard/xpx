use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    Expr, ExprAttribute, ExprCall, ExprContext, StmtImportFrom, token::TokenKind,
};
use ruff_text_size::{Ranged, TextRange};

use super::imported_name;
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklego/deprecated-in-sklego",
    name: "deprecated-in-sklego",
    pack: Pack::Sklego,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace deprecated scikit-lego names, arguments, and fitted attributes.",
};

// Import aliases are statements and never reach the expression visitor.
pub fn check_import(checker: &mut Checker<'_>, stmt: &StmtImportFrom) {
    if stmt.level != 0
        || stmt
            .module
            .as_deref()
            .is_none_or(|module| module.split('.').next() != Some("sklego"))
    {
        return;
    }
    for alias in &stmt.names {
        renamed(checker, alias.name.as_str(), alias.name.range());
    }
}

pub fn check<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    match expr {
        Expr::Call(call) => keyword(checker, call),
        Expr::Name(n) if n.ctx == ExprContext::Load => {
            reference(checker, expr, n.id.as_str(), n.range());
        }
        Expr::Attribute(a) if a.ctx == ExprContext::Load => {
            reference(checker, expr, a.attr.as_str(), a.attr.range());
            attribute(checker, a);
        }
        _ => {}
    }
}

fn reference(checker: &mut Checker<'_>, expr: &Expr, name: &str, range: TextRange) {
    if matches!(name, "KlusterFoldValidation" | "PandasTypeSelector")
        && imported_name(checker, expr, "sklego") == Some(name)
    {
        renamed(checker, name, range);
    }
}

fn renamed(checker: &mut Checker<'_>, name: &str, range: TextRange) {
    let (replacement, message): (&str, &str) = match name {
        "KlusterFoldValidation" => (
            "ClusterFoldValidation",
            "KlusterFoldValidation warns since scikit-lego 0.8.2 and only calls ClusterFoldValidation. Use ClusterFoldValidation.",
        ),
        "PandasTypeSelector" => (
            "TypeSelector",
            "PandasTypeSelector warns since scikit-lego 0.9.0 and is a subclass of TypeSelector that adds nothing. Use TypeSelector, which also takes Polars frames.",
        ),
        _ => return,
    };
    checker.report_with_fix(
        &RULE,
        range,
        message,
        Fix::unsafe_edit(Edit::range_replacement(replacement.into(), range)),
    );
}

fn keyword(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    if let Some(date) = args.find_keyword("date_serie")
        && let Some(key) = &date.arg
        && args.find_keyword("date_series").is_none()
        && imported_name(checker, &call.func, "sklego") == Some("TimeGapSplit")
    {
        let fix = Fix::unsafe_edit(Edit::range_replacement("date_series".into(), key.range()));
        let message = "TimeGapSplit renamed date_serie= to date_series= in scikit-lego 0.9.9, and date_serie= warns. Pass date_series= instead.";
        checker.report_with_fix(&RULE, date.range(), message, fix);
    }
    if let Some(penalty) = args.find_keyword("penalty")
        && matches!(checker.slice(&penalty.value), "'none'" | "\"none\"")
        && let Some(name @ ("DemographicParityClassifier" | "EqualOpportunityClassifier")) =
            imported_name(checker, &call.func, "sklego")
    {
        let fix = Fix::unsafe_edit(Edit::range_replacement(
            "None".into(),
            penalty.value.range(),
        ));
        let message = format!(
            "{name} warns on penalty=\"none\" since scikit-lego 0.9.1. Pass penalty=None, which fits the same coefficients."
        );
        checker.report_with_fix(&RULE, penalty.range(), message, fix);
    }
}

fn attribute<'a>(checker: &mut Checker<'a>, a: &'a ExprAttribute) {
    let attr = a.attr.as_str();
    if matches!(a.value.as_ref(), Expr::Name(n) if matches!(n.id.as_str(), "self" | "cls")) {
        return;
    }
    let classes: &[&str] = match attr {
        "dim_" => &[
            "RandomRegressor",
            "RandomAdder",
            "DictMapper",
            "OutlierRemover",
        ],
        "num_fit_cols_" => &["GaussianMixtureNB", "BayesianGaussianMixtureNB"],
        "n_columns_" => &["ColumnCapper"],
        "num_cols_" => &["IntervalEncoder"],
        "n_levels_" => &["HierarchicalRegressor", "HierarchicalClassifier"],
        "coefs_" if coefficient_context(checker) => &[],
        "allowed_strategies" | "allowed_methods" | "allowed_effects" => {
            let message = format!(
                "{attr} warns since scikit-lego 0.7.0. The values it returns are fixed, so write them out where the code needs them."
            );
            checker.report(&RULE, a.range(), message);
            return;
        }
        _ => return,
    };
    let matches_class = |expr| from_class(checker, expr, classes);
    if !classes.is_empty()
        && !matches_class(&a.value)
        && !checker.all_assignments_match(&a.value, matches_class)
    {
        return;
    }
    let (replacement, since) = match attr {
        "n_levels_" => ("n_fitted_levels_", "0.9.0"),
        "coefs_" => ("coef_", "0.7.0"),
        _ => ("n_features_in_", "0.7.0"),
    };
    let message = format!(
        "{attr} warns since scikit-lego {since} and returns {replacement}. Read {replacement} instead."
    );
    let fix = Fix::unsafe_edit(Edit::range_replacement(replacement.into(), a.attr.range()));
    checker.report_with_fix(&RULE, a.range(), message, fix);
}

fn from_class(checker: &Checker<'_>, mut expr: &Expr, classes: &[&str]) -> bool {
    while let Expr::Call(call) = expr {
        if let Some(name) = imported_name(checker, &call.func, "sklego") {
            return classes.contains(&name);
        }
        let Expr::Attribute(method) = call.func.as_ref() else {
            return false;
        };
        expr = &method.value;
    }
    false
}

fn coefficient_context(checker: &Checker<'_>) -> bool {
    let mut found = false;
    for token in checker
        .tokens()
        .iter()
        .filter(|t| t.kind() == TokenKind::Identifier)
    {
        let name = checker.slice(token);
        if name.starts_with("MLP") {
            return false;
        }
        found |= matches!(name, "ProbWeightRegression" | "DeadZoneRegressor");
    }
    found
}
