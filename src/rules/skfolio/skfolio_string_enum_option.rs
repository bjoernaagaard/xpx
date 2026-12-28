use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::has_valid_import_binding;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/skfolio-string-enum-option",
    name: "skfolio-string-enum-option",
    pack: Pack::Skfolio,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use RiskMeasure and ObjectiveFunction members for optimizer options.",
};

const RISK: &str = "A string risk_measure such as 'variance' raises AttributeError during skfolio fit. Pass a RiskMeasure member.";
const OBJECTIVE: &str = "A string objective_function such as 'minimize_risk' raises TypeError during skfolio MeanRisk fit. Pass an ObjectiveFunction member.";

const MEASURES: &[&str] = &[
    "VARIANCE",
    "SEMI_VARIANCE",
    "STANDARD_DEVIATION",
    "SEMI_DEVIATION",
    "MEAN_ABSOLUTE_DEVIATION",
    "FIRST_LOWER_PARTIAL_MOMENT",
    "CVAR",
    "EVAR",
    "WORST_REALIZATION",
    "CDAR",
    "MAXIMUM_DRAWDOWN",
    "AVERAGE_DRAWDOWN",
    "EDAR",
    "ULCER_INDEX",
    "GINI_MEAN_DIFFERENCE",
    "VALUE_AT_RISK",
    "DRAWDOWN_AT_RISK",
    "ENTROPIC_RISK_MEASURE",
    "FOURTH_CENTRAL_MOMENT",
    "FOURTH_LOWER_PARTIAL_MOMENT",
    "ANNUALIZED_VARIANCE",
    "ANNUALIZED_SEMI_VARIANCE",
    "ANNUALIZED_STANDARD_DEVIATION",
    "ANNUALIZED_SEMI_DEVIATION",
];
const OBJECTIVES: &[&str] = &[
    "MINIMIZE_RISK",
    "MAXIMIZE_RETURN",
    "MAXIMIZE_UTILITY",
    "MAXIMIZE_RATIO",
];

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    for kw in &call.arguments.keywords {
        let (module, enum_name, members, message) = match kw.arg.as_deref() {
            Some("risk_measure") => ("measures", "RiskMeasure", MEASURES, RISK),
            Some("objective_function") if name == "MeanRisk" => {
                ("optimization", "ObjectiveFunction", OBJECTIVES, OBJECTIVE)
            }
            _ => continue,
        };
        let Some(value) = kw.value.as_string_literal_expr() else {
            continue;
        };
        let Some(member) = members
            .iter()
            .find(|m| m.eq_ignore_ascii_case(value.value.to_str()))
        else {
            checker.report(&RULE, call.range(), message);
            continue;
        };
        let fix = (!checker.indexer().comment_ranges().intersects(value.range())
            && has_valid_import_binding(
                checker,
                enum_name,
                &["skfolio", module, enum_name],
                call.start(),
            ))
        .then(|| {
            Fix::unsafe_edit(Edit::range_replacement(
                format!("{enum_name}.{member}"),
                value.range(),
            ))
        });
        checker.report_full(&RULE, RULE.severity, kw.range(), message, fix);
    }
}
