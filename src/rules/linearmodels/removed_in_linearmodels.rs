use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{ExprAttribute, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::linearmodels::{expected_to_raise, is_result};

pub static RULE: RuleMeta = RuleMeta {
    id: "linearmodels/removed-in-linearmodels",
    name: "removed-in-linearmodels",
    pack: Pack::Linearmodels,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace forms that linearmodels no longer has.",
};

const UTILITY_MESSAGE: &str = "linearmodels.utility was removed in linearmodels 4.18, and the import raises ModuleNotFoundError. MissingValueWarning and the other warnings are in linearmodels.shared.exceptions, AttrDict is in linearmodels.shared.utility, WaldTestStatistic and InvalidTestStatistic are in linearmodels.shared.hypotheses, and has_constant is in linearmodels.shared.linalg.";
const LINEAR_CONSTRAINT_MESSAGE: &str = "test_linear_constraint was removed in linearmodels 4.15 and raises AttributeError. It was renamed wald_test, which takes the same restriction and value.";

/// Check the imports of `linearmodels.utility`.
pub fn check_stmt(checker: &mut Checker<'_>, stmt: &Stmt) {
    let imports_utility = match stmt {
        Stmt::Import(import) => import.names.iter().any(|alias| {
            alias
                .name
                .strip_prefix("linearmodels.utility")
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        }),
        Stmt::ImportFrom(import) => {
            import.level == 0 && import.module.as_deref() == Some("linearmodels.utility")
        }
        _ => false,
    };
    if imports_utility && checker.is_rule_enabled(&RULE) && !expected_to_raise(checker) {
        checker.report(RULE.since("4.18"), stmt.range(), UTILITY_MESSAGE);
    }
}

/// Check `<result>.test_linear_constraint`.
pub fn check_attribute<'a>(checker: &mut Checker<'a>, attribute: &'a ExprAttribute) {
    if attribute.attr.as_str() == "test_linear_constraint"
        && attribute.ctx.is_load()
        && checker.is_rule_enabled(&RULE)
        && is_result(
            checker,
            &attribute.value,
            &["OLS", "IV2SLS", "IVLIML", "IVGMM"],
        )
        && !expected_to_raise(checker)
    {
        let rename = Edit::range_replacement("wald_test".to_string(), attribute.attr.range());
        checker.report_with_fix(
            RULE.since("4.15"),
            attribute.range(),
            LINEAR_CONSTRAINT_MESSAGE,
            Fix::unsafe_edit(rename),
        );
    }
}
