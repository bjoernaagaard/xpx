use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Stmt, UnaryOp};
use ruff_text_size::Ranged;

use super::{argument_range, has_comment, numpy_attr, one_arg};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/where-tuple-length",
    name: "where-tuple-length",
    pack: Pack::Numpy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Use count_nonzero or any instead of len or truthiness on one-arg np.where/np.nonzero.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    if name == "len" {
        check_len(checker, call);
        return;
    }
    check_truthiness(checker, call);
}

fn check_len(checker: &mut Checker<'_>, call: &ExprCall) {
    if !checker.semantic().match_builtin_expr(&call.func, "len") {
        return;
    }
    let Some(Expr::Call(inner)) = one_arg(call) else {
        return;
    };
    let Some((np, cond)) = single_arg_where_or_nonzero(checker, inner) else {
        return;
    };
    let f = checker.slice(&*inner.func);
    let c = checker.slice(argument_range(checker, cond, &inner.arguments));
    let fix = (!has_comment(checker, call)).then(|| {
        Fix::unsafe_edit(Edit::range_replacement(
            format!("{np}.count_nonzero({c})"),
            call.range(),
        ))
    });
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        format!(
            "{f} returns a tuple with one array per dimension, so its length is the number of dimensions and not the number of matches. Write {np}.count_nonzero({c})."
        ),
        fix,
    );
}

fn check_truthiness(checker: &mut Checker<'_>, call: &ExprCall) {
    if !in_boolean_context(checker, call) {
        return;
    }
    let Some((np, cond)) = single_arg_where_or_nonzero(checker, call) else {
        return;
    };
    let f = checker.slice(&*call.func);
    let c = checker.slice(argument_range(checker, cond, &call.arguments));
    let fix = (!has_comment(checker, call)).then(|| {
        Fix::unsafe_edit(Edit::range_replacement(
            format!("{np}.any({c})"),
            call.range(),
        ))
    });
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        format!(
            "{f} returns a tuple with one array per dimension, and that tuple is true even when nothing matched. Write {np}.any({c})."
        ),
        fix,
    );
}

fn single_arg_where_or_nonzero<'a, 'b>(
    checker: &Checker<'a>,
    call: &'b ExprCall,
) -> Option<(&'a str, &'b Expr)> {
    let attr = numpy_attr(checker, &call.func)?;
    if !matches!(attr.attr.as_str(), "where" | "nonzero") {
        return None;
    }
    let arg = one_arg(call)?;
    if arg.is_starred_expr() || arg.is_generator_expr() {
        return None;
    }
    Some((checker.slice(&*attr.value), arg))
}

fn in_boolean_context(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let range = call.range();
    if let Some(parent) = checker.semantic().current_expression_parent() {
        return match parent {
            Expr::UnaryOp(unary) => unary.op == UnaryOp::Not && unary.operand.range() == range,
            Expr::BoolOp(bool_op) => bool_op.values.iter().any(|v| v.range() == range),
            Expr::If(if_expr) => if_expr.test.range() == range,
            _ => false,
        };
    }
    match checker.semantic().current_statement() {
        Stmt::If(if_stmt) => {
            if_stmt.test.range() == range
                || if_stmt
                    .elif_else_clauses
                    .iter()
                    .any(|clause| clause.test.as_ref().is_some_and(|t| t.range() == range))
        }
        Stmt::While(while_stmt) => while_stmt.test.range() == range,
        _ => false,
    }
}
