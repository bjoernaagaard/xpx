use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/merge-without-validate",
    name: "merge-without-validate",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Prove join keys unique or pass validate to prevent row multiplication.",
};

#[cfg(feature = "typed")]
pub(crate) use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::diagnostic::{Evidence, Fact};
    use crate::rules::pandas::{Receiver, is_module_name, literal};
    use ruff_python_ast::{Expr, ExprCall};
    use ruff_text_size::Ranged;

    use crate::types::key_provenance::pandas_merge_keys_proven;

    pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, function: bool) {
        let offset = usize::from(function);
        if call
            .arguments
            .find_argument_value("validate", 11 + offset)
            .is_some()
            || matches!(
                call.arguments
                    .find_argument_value("how", 1 + offset)
                    .and_then(literal),
                Some("cross" | "left_anti" | "right_anti")
            )
        {
            return;
        }
        let left = if function {
            call.arguments.find_argument_value("left", 0)
        } else {
            call.func.as_attribute_expr().map(|a| &*a.value)
        };
        let Some(left) = left else {
            return;
        };
        if !function
            && (is_module_name(checker, left)
                || matches!(left,Expr::Name(n) if matches!(n.id.as_str(),"pd"|"pandas")))
        {
            return;
        }
        let Some(proof) = Receiver::infer(checker, left) else {
            return;
        };
        if proof.known() && !proof.frame() {
            return;
        }
        let Some(facts) = checker.facts() else {
            return;
        };
        if pandas_merge_keys_proven(facts, call, left, function) {
            return;
        }
        let mut diagnostic = checker.diagnostic(
            &RULE, call.range(),
            "This merge can silently duplicate rows. Prove the key unique first, or pass validate=.",
        );
        diagnostic.evidence.push(proof.evidence);
        diagnostic.evidence.push(Evidence::new(
            call.arguments.range(),
            Fact::Note("The merge has no validate argument and key uniqueness is unproven.".into()),
        ));
        checker.emit(diagnostic);
    }
}
