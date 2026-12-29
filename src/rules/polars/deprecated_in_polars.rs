use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/deprecated-in-polars",
    name: "deprecated-in-polars",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Replace deprecated Polars binning, dtype and concatenation APIs and review unstable Avro I/O.",
};

#[cfg(feature = "typed")]
pub use typed::{check, check_call};

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::edits::remove_keyword_argument;
    use crate::rules::arch::{has_keyword_unpacking, keyword_value};
    use crate::rules::polars::typed::{
        ELEMENT, has_trivia, instances, member_evidence, member_name, migration_fix, targets_since,
    };
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ExprContext};
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, expr: &Expr, attr: &ExprAttribute) {
        if attr.ctx != ExprContext::Load {
            return;
        }
        let (diagnostic, variant) = match attr.attr.as_str() {
            "cut" | "qcut" if targets_since(checker, &[2, 0]) => {
                let Some(evidence) = instances(checker, &attr.value, ELEMENT) else {
                    return;
                };
                let mut diagnostic = checker.diagnostic(
                    &RULE,
                    attr.range(),
                    "Use bin_intervals or bin_quantiles with explicit labels and interval closure instead of cut or qcut.",
                );
                diagnostic.evidence = evidence;
                (diagnostic, RULE.since("2.0"))
            }
            "Utf8" if member_name(checker, expr) == Some("Utf8") => {
                let Some(evidence) = member_evidence(checker, expr, "Utf8") else {
                    return;
                };
                let mut diagnostic = checker.diagnostic(
                    &RULE,
                    attr.range(),
                    "Utf8 is an alias for the Polars String dtype. Use String in new code.",
                );
                diagnostic.evidence = evidence;
                let edit = Edit::range_replacement("String".into(), attr.attr.range());
                diagnostic.fix = Some(migration_fix(checker, edit));
                (
                    diagnostic,
                    RULE.bounded(None, None).replacement(&[0, 20, 3]),
                )
            }
            _ => return,
        };
        checker.emit_variant(diagnostic, variant);
    }

    pub fn check_call(checker: &mut Checker<'_>, call: &ExprCall) {
        if let Expr::Attribute(attr) = &*call.func
            && attr.attr.as_str() == "write_avro"
        {
            if !targets_since(checker, &[2, 0]) {
                return;
            }
            let Some(evidence) = instances(checker, &attr.value, &["DataFrame"]) else {
                return;
            };
            let mut diagnostic = checker.diagnostic(
                &RULE,
                call.range(),
                "Polars Avro writes are unstable. Choose a stable format if you need a stable API.",
            );
            diagnostic.evidence = evidence;
            checker.emit_variant(diagnostic, RULE.since("2.0"));
            return;
        }
        let Some(member @ ("concat" | "union" | "read_avro")) = member_name(checker, &call.func)
        else {
            return;
        };
        if !targets_since(checker, &[2, 0]) {
            return;
        }
        let (message, fix) = if member == "read_avro" {
            (
                "Polars Avro reads are unstable. Choose a stable format if you need a stable API.",
                None,
            )
        } else {
            let Some(strict) = call.arguments.find_keyword("strict") else {
                return;
            };
            if !matches!(&strict.value, Expr::BooleanLiteral(b) if b.value)
                || !matches!(keyword_value(call, "how"), Some(Expr::StringLiteral(how)) if how.value.to_str() == "horizontal")
            {
                return;
            }
            let fix = remove_keyword_argument(
                &call.arguments,
                strict,
                checker.tokens(),
                checker.source(),
            )
            .map(|edit| {
                if has_trivia(checker, &call.arguments)
                    || has_keyword_unpacking(&call.arguments)
                    || call.arguments.args.iter().any(Expr::is_starred_expr)
                {
                    Fix::unsafe_edit(edit)
                } else {
                    migration_fix(checker, edit)
                }
            });
            (
                "Omit strict=True because horizontal concatenation already requires equal heights.",
                fix,
            )
        };
        let Some(evidence) = member_evidence(checker, &call.func, member) else {
            return;
        };
        let mut diagnostic = checker.diagnostic(&RULE, call.range(), message);
        diagnostic.evidence = evidence;
        diagnostic.fix = fix;
        checker.emit_variant(diagnostic, RULE.since("2.0").replacement(&[2, 0]));
    }
}
