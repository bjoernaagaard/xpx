use ruff_python_ast::{Expr, ExprSubscript, Stmt, UnaryOp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    is_dict_name, is_integer_literal, is_repeatable_receiver, method_without_arguments,
    parenthesized_if_multiline, range_in_parent, replacement, single_index,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/write-through-values",
    name: "write-through-values",
    pack: Pack::Pandas,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Assign with `.loc`, because the array behind a column is read-only.",
};

/// Check the targets of an assignment for `df["a"].values[0]` and `df["a"].to_numpy()[0]`.
pub fn check<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let targets = match stmt {
        Stmt::Assign(assign) => assign.targets.as_slice(),
        Stmt::AugAssign(assign) => std::slice::from_ref(assign.target.as_ref()),
        // `target: int` without a value writes nothing.
        Stmt::AnnAssign(assign) if assign.value.is_some() => {
            std::slice::from_ref(assign.target.as_ref())
        }
        _ => return,
    };
    for target in targets {
        if let Expr::Subscript(write) = target
            && let Some(owner) = array_owner(&write.value)
        {
            let fix = loc_target(checker, write, owner)
                .and_then(|text| replacement(checker, write.range(), text));
            checker.report_full(
                &RULE,
                RULE.severity,
                write.range(),
                "The array behind a column is read-only under copy-on-write, so this write raises \
                 ValueError. Assign with .loc instead, as in df.loc[df.index[0], \"a\"] = value.",
                fix,
            );
        }
    }
}

/// `x` in `x.values` and `x.to_numpy()`.
fn array_owner(array: &Expr) -> Option<&Expr> {
    match array {
        Expr::Attribute(attr) if attr.attr.as_str() == "values" => Some(&attr.value),
        _ => match method_without_arguments(array)? {
            (owner, "to_numpy") => Some(owner),
            _ => None,
        },
    }
}

/// `df.loc[df.index[0], "a"]` for `df["a"].values[0]`.
fn loc_target(checker: &Checker<'_>, write: &ExprSubscript, owner: &Expr) -> Option<String> {
    let (frame, column) = single_index(owner)?;
    let is_frame = matches!(frame, Expr::Name(_) | Expr::Attribute(_))
        && is_repeatable_receiver(frame)
        && !is_dict_name(checker, frame);
    if !is_frame
        || !matches!(column, Expr::StringLiteral(_) | Expr::FString(_))
        || !is_position(&write.slice)
    {
        return None;
    }
    let frame = parenthesized_if_multiline(
        checker,
        frame,
        range_in_parent(checker, frame, owner.into()),
    );
    Some(format!(
        "{frame}.loc[{frame}.index[{}], {}]",
        checker.slice(write.slice.as_ref()),
        checker.slice(column)
    ))
}

/// Returns `true` for `0`, `-1` and a name.
fn is_position(index: &Expr) -> bool {
    match index {
        Expr::Name(_) => true,
        Expr::UnaryOp(unary) => unary.op != UnaryOp::Not && is_integer_literal(&unary.operand),
        _ => is_integer_literal(index),
    }
}
