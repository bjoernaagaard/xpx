use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/frame-append",
    name: "frame-append",
    pack: Pack::Pandas,
    severity: Severity::Error,
    fix_safety: FixSafety::Safe,
    summary: "Replace the removed append method with pandas.concat.",
};

#[cfg(feature = "typed")]
pub(crate) use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::diagnostic::{Evidence, Fact};
    use crate::edits::range_in_parent;
    use crate::rules::pandas::{Receiver, has_comment, lists_every_argument, receiver_source};
    use crate::types::{ProbeId, TypeProvider, TypeUncertainty};
    use ruff_diagnostics::Fix;
    use ruff_python_ast::{Expr, ExprCall, Stmt};
    use ruff_text_size::Ranged;

    use crate::edits::{expression_edit, has_valid_import_binding};

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
        let Some(attr) = call.func.as_attribute_expr() else {
            return;
        };
        if !checker.targets_since("pandas", &[2, 0])
            || matches!(&*attr.value,Expr::Attribute(a) if matches!(a.attr.as_str(),"index"|"columns"))
            || matches!(&*attr.value,Expr::Name(n) if n.id.ends_with("np")||n.id.ends_with("numpy"))
        {
            return;
        }
        let keyword = call.arguments.keywords.iter().any(|kw| {
            matches!(
                kw.arg.as_deref(),
                Some("ignore_index" | "sort" | "verify_integrity")
            )
        });
        let used = match checker.semantic().current_expression_parent() {
            Some(Expr::Call(_) | Expr::Tuple(_)) => true,
            Some(Expr::Attribute(a)) => a.value.range() == call.range(),
            Some(Expr::Subscript(s)) => s.value.range() == call.range(),
            None => matches!(
                checker.semantic().current_statement(),
                Stmt::Assign(_) | Stmt::AnnAssign(_) | Stmt::Return(_)
            ),
            _ => false,
        };
        if !keyword && !used {
            return;
        }
        let mut diagnostic = checker.diagnostic(
            &RULE, call.range(),
            "DataFrame.append and Series.append were removed. Collect the parts and call pandas.concat once.",
        );
        let Some(proof) = Receiver::infer(checker, &attr.value) else {
            // In a loop the removed call itself can feed Unknown back into
            // an otherwise concrete DataFrame. Report it, never rewrite it.
            if checker.in_loop()
                && let Some(facts) = checker.facts()
            {
                let ty = facts
                    .provider()
                    .matches_probe(&attr.value, ProbeId::PandasDataFrame);
                if ty.uncertainty == TypeUncertainty::PartialUnion
                    && ty
                        .matched_fqns
                        .iter()
                        .any(|c| c.matches("pandas.core.frame", "DataFrame"))
                {
                    diagnostic
                        .evidence
                        .push(Evidence::new(attr.value.range(), Fact::Type(ty)));
                    checker.emit_variant(diagnostic, RULE.since("2.0"));
                }
            }
            return;
        };
        if proof.known() && !proof.frame_or_series() {
            return;
        }
        if proof.frame()
            && let Some((fix, other)) = concat(checker, call)
        {
            diagnostic.evidence.push(other);
            diagnostic.fix = Some(fix);
        }
        diagnostic.evidence.insert(0, proof.evidence);
        checker.emit_variant(diagnostic, RULE.since("2.0"));
    }

    fn concat(checker: &Checker<'_>, call: &ExprCall) -> Option<(Fix, Evidence)> {
        let [other] = call.arguments.args.as_ref() else {
            return None;
        };
        if checker.in_loop()
            || has_comment(checker, call.range())
            || !lists_every_argument(&call.arguments)
            || crate::edits::in_debug_field(checker, call.range())
            || (checker.semantic().in_annotation()
                && checker.semantic().future_annotations_or_stub())
            || !has_valid_import_binding(checker, "pd", &["pandas"], call.start())
        {
            return None;
        }
        let proof = Receiver::infer(checker, other)?;
        if !proof.frame() {
            return None;
        }
        let suffix = match call.arguments.keywords.as_ref() {
            [] => String::new(),
            [kw] if kw.arg.as_deref() == Some("ignore_index") => format!(", {}", checker.slice(kw)),
            _ => return None,
        };
        let receiver = receiver_source(checker, call);
        let value = checker.slice(range_in_parent(checker, other, (&call.arguments).into()));
        let edit = expression_edit(
            checker,
            call.range(),
            format!("pd.concat([{receiver}, {value}]{suffix})"),
        );
        Some((Fix::safe_edit(edit), proof.evidence))
    }
}
