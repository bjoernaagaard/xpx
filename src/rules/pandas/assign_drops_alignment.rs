use ruff_python_ast::{Expr, ExprAttribute, Stmt};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    deletion, is_dict_name, method_suffix_range, method_without_arguments, single_index,
    value_range,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/assign-drops-alignment",
    name: "assign-drops-alignment",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Assign a column of another frame without dropping its index.",
};

/// Check the assigned value: `other["b"].values`, `.to_numpy()` or `.tolist()`.
pub fn check<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(attr) = values_without_index(expr) else {
        return;
    };
    let Some((Expr::Name(other), _)) = single_index(&attr.value) else {
        return;
    };
    let Some((frame, reported, start)) = assignment_of(checker, expr) else {
        return;
    };
    if frame == other.id.as_str() {
        return;
    }
    let column = checker.slice(value_range(checker, attr));
    let message = format!(
        "This drops the index of {other}, so its rows are paired with {frame} by position. With \
         the same rows in another order, every value lands on the wrong row. Write \
         {start}{column}, which pairs the rows by index label, or merge the two frames on a key \
         column.",
        other = other.id
    );
    let dropped = match expr {
        Expr::Call(call) => method_suffix_range(checker, call),
        _ => Some(TextRange::new(value_range(checker, attr).end(), expr.end())),
    };
    let fix = dropped.and_then(|range| deletion(checker, range));
    checker.report_full(&RULE, RULE.severity, reported, message, fix);
}

fn values_without_index(expr: &Expr) -> Option<&ExprAttribute> {
    match expr {
        Expr::Attribute(attr) if attr.attr.as_str() == "values" => Some(attr),
        Expr::Call(call) => {
            let (_, "to_numpy" | "tolist") = method_without_arguments(expr)? else {
                return None;
            };
            call.func.as_attribute_expr()
        }
        _ => None,
    }
}

/// The name of the frame that gets `value`, the range to report, and the source of the assignment
/// up to `value`: `df["a"] = `, `df.loc[:, "a"] = `, or `a=` in `df.assign(a=...)`.
fn assignment_of<'a>(
    checker: &Checker<'a>,
    value: &'a Expr,
) -> Option<(&'a str, TextRange, String)> {
    let semantic = checker.semantic();
    match semantic.current_expression_parent() {
        None => {
            let Stmt::Assign(assign) = semantic.current_statement() else {
                return None;
            };
            let [target] = assign.targets.as_slice() else {
                return None;
            };
            let frame = assigned_frame(target)?;
            if assign.value.range() != value.range() || is_dict_name(checker, frame) {
                return None;
            }
            Some((
                frame.as_name_expr()?.id.as_str(),
                assign.range(),
                format!("{} = ", checker.slice(target)),
            ))
        }
        Some(Expr::Call(call)) => {
            let attr = call.func.as_attribute_expr()?;
            let keyword = call
                .arguments
                .keywords
                .iter()
                .find(|keyword| keyword.value.range() == value.range())?;
            let name = keyword.arg.as_deref()?;
            (attr.attr.as_str() == "assign").then_some((
                attr.value.as_name_expr()?.id.as_str(),
                keyword.range(),
                format!("{name}="),
            ))
        }
        Some(_) => None,
    }
}

/// The frame in the target `df["a"]` or `df.loc[:, "a"]`.
fn assigned_frame(target: &Expr) -> Option<&Expr> {
    if let Some((frame, _)) = single_index(target) {
        return Some(frame);
    }
    let Expr::Subscript(subscript) = target else {
        return None;
    };
    let (Expr::Attribute(attr), Expr::Tuple(tuple)) =
        (subscript.value.as_ref(), subscript.slice.as_ref())
    else {
        return None;
    };
    let [Expr::Slice(rows), _] = tuple.elts.as_slice() else {
        return None;
    };
    (attr.attr.as_str() == "loc"
        && rows.lower.is_none()
        && rows.upper.is_none()
        && rows.step.is_none())
    .then_some(attr.value.as_ref())
}
