use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/builtin-on-column",
    name: "builtin-on-column",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Replace Python loops over columns with pandas methods.",
};

#[cfg(feature = "typed")]
pub(crate) use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::rules::pandas::{
        Receiver, builtin_argument, emit_typed, has_comment, has_name_word, is_test_path, literal,
        method_without_arguments, receiver_source, single_argument,
    };
    use ruff_diagnostics::Fix;
    use ruff_python_ast::{Expr, ExprCall};
    use ruff_text_size::Ranged;

    use crate::edits::expression_edit;

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
        if is_test_path(checker.path()) {
            return;
        }
        let Some(arg) = single_argument(call) else {
            return;
        };
        let semantic = checker.semantic();
        let function = if semantic.matches_qualified_name(&call.func, &["collections", "Counter"])
            && checker.resolves_unambiguously_to_module(&call.func, "collections")
        {
            "Counter"
        } else if semantic.matches_qualified_name(&call.func, &["numpy", "array"])
            && checker.resolves_unambiguously_to_module(&call.func, "numpy")
        {
            "array"
        } else if let Some(name) = semantic.resolve_builtin_symbol(&call.func) {
            name
        } else {
            return;
        };
        if function == "set"
            && let Some(Expr::Call(parent)) = semantic.current_expression_parent()
            && semantic.match_builtin_expr(&parent.func, "len")
        {
            return;
        }
        let Some((receiver, method, source)) = column_operation(checker, function, arg) else {
            return;
        };
        let Some(proof) = Receiver::infer(checker, receiver) else {
            return;
        };
        let vector = method == "nunique(dropna=False)";
        let mask = arg.is_compare_expr();
        let direct = vector || mask || function == "array";
        if !direct && !proof.frame() && !has_name_word(receiver, &["df", "frame"]) {
            return;
        }
        let safe = vector && proof.series_or_index() && !receiver.is_subscript_expr();
        let replacement = if method == "unique" {
            format!("set({source}.unique())")
        } else if vector {
            format!("{source}.{method}")
        } else {
            format!("{source}.{method}()")
        };
        let fix = if (!direct && !proof.frame()) || has_comment(checker, call.range()) {
            None
        } else {
            let edit = expression_edit(checker, call.range(), replacement);
            Some(if safe {
                Fix::safe_edit(edit)
            } else {
                Fix::unsafe_edit(edit)
            })
        };
        emit_typed(
            checker,
            &RULE,
            call.range(),
            format!(
                "Use the column method {method} instead of walking the values with {function}."
            ),
            proof.evidence,
            fix,
        );
    }

    fn column_operation<'a>(
        checker: &Checker<'_>,
        function: &str,
        arg: &'a Expr,
    ) -> Option<(&'a Expr, &'a str, String)> {
        if let Some((value, method)) = method_without_arguments(arg) {
            let replacement = match (function, method) {
                ("len", "unique") => "nunique(dropna=False)",
                ("array", "tolist") => "to_numpy",
                _ => return None,
            };
            return Some((
                value,
                replacement,
                receiver_source(checker, arg.as_call_expr()?).into(),
            ));
        }
        if let ("sum", Expr::Compare(mask)) = (function, arg) {
            let column = mask.operands.first()?.as_subscript_expr()?;
            literal(&column.slice)?;
            return Some((&column.value, "sum", format!("({})", checker.slice(arg))));
        }
        let (column, method) = match function {
            "sum" => (arg, "sum"),
            "min" => (arg, "min"),
            "max" => (arg, "max"),
            "list" => (arg, "tolist"),
            "Counter" => (arg, "value_counts"),
            "set" => (arg, "unique"),
            "len" => (builtin_argument(checker, arg, "set")?, "nunique"),
            _ => return None,
        };
        let column = match column {
            Expr::Attribute(attr)
                if attr.attr.as_str() == "values" && matches!(function, "set" | "len") =>
            {
                attr.value.as_ref()
            }
            other => other,
        };
        let subscript = column.as_subscript_expr()?;
        literal(&subscript.slice)?;
        Some((&subscript.value, method, checker.slice(column).into()))
    }
}
