use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::{Ranged, TextRange, TextSize};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/skfolio-invalid-convex-bounds",
    name: "skfolio-invalid-convex-bounds",
    pack: Pack::Skfolio,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Detect contradictory weight bounds, negative penalties and invalid tail probabilities.",
};

const BOUNDS: &str = "The minimum asset weight exceeds the maximum. With min_weights=0.7 and max_weights=0.2, the skfolio solver reported infeasible constraints.";
const PENALTY: &str = "Negative l1_coef or l2_coef can make the skfolio objective nonconvex. MeanRisk raised DCPError for each coefficient at -0.1.";
const CONFIDENCE: &str = "The skfolio confidence level is outside [0, 1]. At -0.2 or 1.2, the selected tail measure gave an unbounded objective or an invalid logarithm.";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let args = &call.arguments;
    let number = |key| super::number(&args.find_keyword(key)?.value);
    if let (Some(min), Some(max)) = (number("min_weights"), number("max_weights"))
        && min > max
    {
        checker.report(&RULE, call.range(), BOUNDS);
    }
    if name == "MeanRisk" {
        let mut edits = ["l1_coef", "l2_coef"].into_iter().filter_map(|key| {
            let value = &args.find_keyword(key)?.value;
            (super::number(value)? < 0.0)
                .then(|| Edit::range_deletion(TextRange::at(value.start(), TextSize::new(1))))
        });
        if let Some(first) = edits.next() {
            checker.report_with_fix(
                &RULE,
                call.range(),
                PENALTY,
                Fix::unsafe_edits(first, edits),
            );
        }
    }
    let Some(measure) = args.find_keyword("risk_measure") else {
        return;
    };
    if !checker.resolves_unambiguously_to_module(&measure.value, "skfolio") {
        return;
    }
    let Some(qualified) = checker.semantic().resolve_qualified_name(&measure.value) else {
        return;
    };
    let ["skfolio", .., "RiskMeasure", risk] = qualified.segments() else {
        return;
    };
    let key = match *risk {
        "CVAR" => "cvar_beta",
        "EVAR" => "evar_beta",
        "CDAR" => "cdar_beta",
        _ => return,
    };
    if let Some(beta) = args.find_keyword(key)
        && super::number(&beta.value).is_some_and(|n| !(0.0..=1.0).contains(&n))
    {
        let edit = super::set_option(checker, call, Some(&beta.value), key, "0.95");
        checker.report_full(
            &RULE,
            Severity::Warning,
            call.range(),
            CONFIDENCE,
            edit.map(Fix::unsafe_edit),
        );
    }
}
