use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::append_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::lists_every_argument;

pub static RULE: RuleMeta = RuleMeta {
    id: "tslearn/imputer-constant-missing-value",
    name: "imputer-constant-missing-value",
    pack: Pack::Tslearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Provide a fill value for constant time series imputation.",
};

const MESSAGE: &str = "TimeSeriesImputer(method=\"constant\") defaults value=math.nan, leaving every NaN unchanged. Pass an explicit constant fill value such as value=0.0.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let args = &call.arguments;
    if !lists_every_argument(args) || args.args.len() > 1 || args.find_keyword("value").is_some() {
        return;
    }
    if args
        .find_argument_value("method", 0)
        .is_some_and(|method| matches!(checker.slice(method), "'constant'" | "\"constant\""))
    {
        let fix = append_argument(checker, args, "value=0.0");
        checker.report_full(&RULE, RULE.severity, call.range(), MESSAGE, fix);
    }
}
