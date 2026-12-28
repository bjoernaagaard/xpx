use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "dspy/deprecated-react-v2",
    name: "deprecated-react-v2",
    pack: Pack::Dspy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Safe,
    summary: "Replace deprecated `dspy.ReActV2` with `dspy.ReAct`.",
};

const ATTR_MESSAGE: &str = "dspy.ReActV2 is deprecated in DSPy 3.5 and will be removed in 3.6. Replace it with dspy.ReAct.";
const DIRECT_MESSAGE: &str = "ReActV2 is deprecated in DSPy 3.5 and will be removed in 3.6. Import and call dspy.ReAct instead.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    match call.func.as_ref() {
        Expr::Attribute(attr) => {
            let edit = Edit::range_replacement("ReAct".to_string(), attr.attr.range());
            checker.report_with_fix(&RULE, call.range(), ATTR_MESSAGE, Fix::safe_edit(edit));
        }
        Expr::Name(_) => {
            checker.report(&RULE, call.range(), DIRECT_MESSAGE);
        }
        _ => {}
    }
}
