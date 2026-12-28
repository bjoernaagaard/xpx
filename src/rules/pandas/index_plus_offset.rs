use ruff_python_ast::{Expr, Operator, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{is_name, qualified_in, range_in_parent, replacement};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/index-plus-offset",
    name: "index-plus-offset",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Move the index with `shift(freq=...)` instead of adding an offset to it.",
};

/// Check `ts.index = ts.index + offset` and `ts.index += offset`.
pub fn check<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some((name, offset)) = moved_index(checker, stmt) else {
        return;
    };
    let text = format!("{name} = {name}.shift(freq={offset})");
    let message = format!(
        "shift(freq=) moves the index by an offset and leaves the values alone. Write {text}."
    );
    // Without a binding in this scope, the new assignment would turn the name into another one.
    let fix = checker
        .semantic()
        .current_scope()
        .has(name)
        .then(|| replacement(checker, stmt.range(), text))
        .flatten();
    checker.report_full(&RULE, RULE.severity, stmt.range(), message, fix);
}

/// The variable whose index moves, and the source of the offset.
fn moved_index<'a>(checker: &Checker<'a>, stmt: &'a Stmt) -> Option<(&'a str, &'a str)> {
    let (name, offset, parent) = match stmt {
        Stmt::Assign(assign) => {
            let ([target], Expr::BinOp(sum)) = (assign.targets.as_slice(), assign.value.as_ref())
            else {
                return None;
            };
            let name = index_owner(target)?;
            if sum.op != Operator::Add || index_owner(&sum.left) != Some(name) {
                return None;
            }
            (name, sum.right.as_ref(), sum.into())
        }
        Stmt::AugAssign(assign) if assign.op == Operator::Add => (
            index_owner(&assign.target)?,
            assign.value.as_ref(),
            assign.into(),
        ),
        _ => return None,
    };
    is_offset(checker, offset).then(|| {
        (
            name,
            checker.slice(range_in_parent(checker, offset, parent)),
        )
    })
}

/// `ts` in `ts.index`.
fn index_owner(expr: &Expr) -> Option<&str> {
    let Expr::Attribute(attr) = expr else {
        return None;
    };
    let owner = attr.value.as_name_expr()?.id.as_str();
    (attr.attr.as_str() == "index" && is_name(&attr.value, owner)).then_some(owner)
}

/// Returns `true` for `pd.Timedelta(...)`, `pd.DateOffset(...)`, `pd.offsets.Day(...)` and
/// `timedelta(...)`, also at the start of arithmetic such as `pd.Timedelta("1h") * 2`.
fn is_offset<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    match expr {
        Expr::BinOp(binary) => is_offset(checker, &binary.left),
        Expr::Call(call) => {
            qualified_in(checker, &call.func, "pandas").is_some_and(|name| {
                matches!(
                    name.segments(),
                    [_, "Timedelta" | "DateOffset"]
                        | [_, "offsets", _]
                        | [_, "tseries", "offsets", _]
                )
            }) || qualified_in(checker, &call.func, "datetime")
                .is_some_and(|name| matches!(name.segments(), [_, "timedelta"]))
        }
        _ => false,
    }
}
