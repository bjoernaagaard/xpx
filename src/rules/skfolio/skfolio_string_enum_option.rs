use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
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
    "MAX_DRAWDOWN",
    "AVERAGE_DRAWDOWN",
    "EDAR",
    "ULCER_INDEX",
    "GINI_MEAN_DIFFERENCE",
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

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str, visible: &[Option<&str>]) {
    for kw in &call.arguments.keywords {
        let (enum_name, members, message) = match kw.arg.as_deref() {
            Some("risk_measure") => ("RiskMeasure", MEASURES, RISK),
            Some("objective_function") if name == "MeanRisk" => {
                ("ObjectiveFunction", OBJECTIVES, OBJECTIVE)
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
            checker.report_fact(
                &RULE,
                call.range(),
                message,
                None,
                Evidence::note(
                    value.range(),
                    "Option is a string literal, not an enum member",
                ),
            );
            continue;
        };
        let fix = (!checker.indexer().comment_ranges().intersects(value.range())
            && visible.contains(&Some(enum_name)))
        .then(|| {
            Fix::unsafe_edit(Edit::range_replacement(
                format!("{enum_name}.{member}"),
                value.range(),
            ))
        });
        checker.report_fact(
            &RULE,
            kw.range(),
            message,
            fix,
            Evidence::note(
                value.range(),
                "Option is a string literal, not an enum member",
            ),
        );
    }
}
