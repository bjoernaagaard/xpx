use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/no-inplace",
    name: "no-inplace",
    pack: Pack::Pandas,
    severity: Severity::Info,
    fix_safety: FixSafety::Mixed,
    summary: "Reassign instead of using inplace=True.",
};

#[cfg(feature = "typed")]
pub(crate) use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::rules::pandas::{
        Receiver, emit_typed, has_bare_line_break, has_comment, inplace_on_column, is_repeatable,
        is_true, lists_every_argument, reads_of_local,
    };
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{Expr, ExprCall, Stmt};
    use ruff_text_size::Ranged;

    use crate::edits::remove_keyword_argument;

    pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
        let Some(kw) = call
            .arguments
            .find_keyword("inplace")
            .filter(|kw| is_true(&kw.value))
        else {
            return;
        };
        let Some(attr) = call.func.as_attribute_expr() else {
            return;
        };
        let stmt = checker.semantic().current_statement();
        if matches!(stmt,Stmt::Assign(s) if s.value.range()==call.range())
            || matches!(stmt,Stmt::AnnAssign(s) if s.value.as_ref().is_some_and(|e|e.range()==call.range()))
        {
            return;
        }
        let standalone = matches!(stmt,Stmt::Expr(s) if s.value.range()==call.range());
        let accessor = attr
            .value
            .as_attribute_expr()
            .filter(|a| matches!(a.attr.as_str(), "cat" | "str" | "dt" | "sparse" | "plot"));
        let base = accessor.map_or(attr.value.as_ref(), |a| &a.value);
        if standalone
            && base
                .as_subscript_expr()
                .is_some_and(inplace_on_column::is_selection)
        {
            return;
        }
        let Some(proof) = Receiver::infer(checker, base) else {
            return;
        };
        let fix = remove_keyword_argument(&call.arguments, kw, checker.tokens(), checker.source())
            .and_then(|remove| {
                if !standalone
                    || !matches!(
                        base,
                        Expr::Name(_) | Expr::Attribute(_) | Expr::Subscript(_)
                    )
                {
                    return Some(Fix::unsafe_edit(remove));
                }
                if !is_repeatable(base)
                    || has_bare_line_break(checker, base)
                    || has_comment(checker, base.range())
                {
                    return None;
                }
                let insert = Edit::insertion(format!("{} = ", checker.slice(base)), stmt.start());
                Some(
                    if proof.frame()
                        && accessor.is_none()
                        && owned_call(checker, base, call, &attr.attr)
                    {
                        Fix::safe_edits(insert, [remove])
                    } else {
                        Fix::unsafe_edits(insert, [remove])
                    },
                )
            });
        let variant = if !standalone || accessor.is_some() {
            (&RULE).into()
        } else if checker.config().targets.before("pandas", "3.0") {
            RULE.bounded(None, Some("3.0"))
        } else {
            RULE.since("3.0")
        };
        emit_typed(
            checker,
            variant.replacement(&[3, 0]),
            call.range(),
            "inplace=True blocks chaining. Reassign the result instead.",
            proof.evidence,
            fix,
        );
    }

    fn owned_call<'a>(
        checker: &Checker<'a>,
        base: &'a Expr,
        call: &ExprCall,
        method: &str,
    ) -> bool {
        if !matches!(
            method,
            "rename"
                | "drop"
                | "dropna"
                | "fillna"
                | "ffill"
                | "bfill"
                | "sort_values"
                | "sort_index"
                | "reset_index"
                | "set_index"
                | "drop_duplicates"
                | "replace"
                | "interpolate"
                | "clip"
                | "where"
                | "mask"
                | "rename_axis"
                | "query"
        ) || checker.in_loop()
            || !checker.semantic().current_scope().kind.is_function()
            || !lists_every_argument(&call.arguments)
            || call
                .arguments
                .iter_source_order()
                .any(|arg| !is_repeatable(arg.value()))
        {
            return false;
        }
        let (Some(name), Some(facts)) = (base.as_name_expr(), checker.facts()) else {
            return false;
        };
        let semantic = checker.semantic();
        let Some(binding) = semantic.resolve_name(name) else {
            return false;
        };
        if !matches!(semantic.binding(binding).statement(semantic),Some(Stmt::Assign(assign)) if assign.targets.len()==1)
        {
            return false;
        }
        let Some(defs) = facts.local_definitions(name) else {
            return false;
        };
        let [def] = defs.as_slice() else {
            return false;
        };
        let Some(origin) = facts.definition_value(*def).and_then(Expr::as_call_expr) else {
            return false;
        };
        // A concrete type alone does not establish ownership. Require a fresh
        // result and no earlier use that could have exposed it to another name.
        let fresh = facts
            .provider()
            .library_member(&origin.func, "pandas")
            .is_some_and(|m| {
                matches!(
                    m.as_str(),
                    "DataFrame" | "concat" | "read_csv" | "read_parquet" | "read_excel" | "merge"
                )
            })
            || origin.func.as_attribute_expr().is_some_and(|attr| {
                attr.attr.as_str() == "copy"
                    && Receiver::infer(checker, &attr.value).is_some_and(|p| p.frame())
            });
        fresh
            && reads_of_local(checker, &name.id).is_some_and(|refs| {
                refs.into_iter().all(|id| {
                    let reference = checker.semantic().reference(id);
                    reference.scope_id() == checker.semantic().scope_id
                        && (reference.range() == name.range() || reference.start() >= call.end())
                })
            })
    }
}
