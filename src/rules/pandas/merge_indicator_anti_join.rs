use ruff_diagnostics::Fix;
use ruff_python_ast::helpers::is_const_true;
use ruff_python_ast::{CmpOp, Expr, ExprCall, ExprCompare, Stmt};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    RowSelection, enclosing_suite, is_name, lists_every_argument, reads_of_local, replacement,
    single_index,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/merge-indicator-anti-join",
    name: "merge-indicator-anti-join",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use `how=\"left_anti\"` (pandas 3.0 and later) instead of filtering on `_merge`.",
};

/// Check `m["_merge"] == "left_only"`.
pub fn check<'a>(checker: &mut Checker<'a>, compare: &'a ExprCompare) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some((indicator, op @ (CmpOp::Eq | CmpOp::NotEq), Expr::StringLiteral(side))) =
        compare.as_single()
    else {
        return;
    };
    let side = side.value.to_str();
    let Some((merged, Expr::StringLiteral(label))) = single_index(indicator) else {
        return;
    };
    if label.value.to_str() != "_merge" || !matches!(side, "left_only" | "right_only" | "both") {
        return;
    }
    let fix = (*op == CmpOp::Eq)
        .then(|| anti_join(checker, compare, merged, side))
        .flatten();
    checker.report_full(
        &RULE,
        RULE.severity,
        compare.range(),
        "pandas 3 has anti joins. Write merge(..., how=\"left_anti\") or how=\"right_anti\" instead \
         of filtering on the _merge column.",
        fix,
    );
}

/// Replace `m = left.merge(right, how="left", indicator=True)` and the `m[m["_merge"] ==
/// "left_only"]` in the next statement, when nothing else reads `m`.
fn anti_join(
    checker: &Checker<'_>,
    compare: &ExprCompare,
    merged: &Expr,
    side: &str,
) -> Option<Fix> {
    let (kept, how) = match side {
        "left_only" => ("left", "left_anti"),
        "right_only" => ("right", "right_anti"),
        _ => return None,
    };
    let semantic = checker.semantic();
    let subscript = semantic.current_expression_parent()?.as_subscript_expr()?;
    if !subscript.ctx.is_load() {
        return None;
    }
    let selection = RowSelection::from_subscript(subscript)?;
    let name = merged.as_name_expr()?.id.as_str();
    let statement = semantic.current_statement();
    if !is_name(selection.frame, name)
        || selection.mask.range() != compare.range()
        || !matches!(
            statement,
            Stmt::Assign(_) | Stmt::AnnAssign(_) | Stmt::Return(_) | Stmt::Expr(_)
        )
        || reads_of_local(checker, name)?.len() != 2
    {
        return None;
    }
    let suite = enclosing_suite(checker, statement, semantic.current_statement_id()?)?;
    let Stmt::Assign(assign) = suite.previous_sibling()? else {
        return None;
    };
    let ([target], Expr::Call(merge)) = (assign.targets.as_slice(), assign.value.as_ref()) else {
        return None;
    };
    if !is_name(target, name) {
        return None;
    }
    let text = format!(
        "{}{}",
        checker.slice(TextRange::new(statement.start(), subscript.start())),
        with_how(checker, merge, kept, how)?
    );
    replacement(
        checker,
        TextRange::new(assign.start(), subscript.end()),
        text,
    )
}

/// `merge` with `how` in place of `how="left"` and without `indicator=True`.
fn with_how(checker: &Checker<'_>, merge: &ExprCall, kept: &str, how: &str) -> Option<String> {
    let arguments = &merge.arguments;
    let is_kept_side =
        |value: &Expr| matches!(value, Expr::StringLiteral(text) if text.value.to_str() == kept);
    if merge.func.as_attribute_expr()?.attr.as_str() != "merge"
        || !lists_every_argument(arguments)
        || !is_const_true(&arguments.find_keyword("indicator")?.value)
        || !is_kept_side(&arguments.find_keyword("how")?.value)
    {
        return None;
    }
    let anti = format!("how=\"{how}\"");
    let arguments: Vec<&str> = arguments
        .iter_source_order()
        .filter_map(|argument| {
            let keyword = argument
                .as_keyword()
                .and_then(|keyword| keyword.arg.as_deref());
            match keyword {
                Some("indicator") => None,
                Some("how") => Some(anti.as_str()),
                _ => Some(checker.slice(argument.range())),
            }
        })
        .collect();
    Some(format!(
        "{}({})",
        checker.slice(merge.func.as_ref()),
        arguments.join(", ")
    ))
}
