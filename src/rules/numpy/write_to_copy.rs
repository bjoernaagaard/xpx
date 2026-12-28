use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::token::parenthesized_range;
use ruff_python_ast::{Expr, ExprSubscript, Operator, Stmt, UnaryOp};
use ruff_text_size::{Ranged, TextRange};

use super::{has_comment, numpy_attr};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/write-to-copy",
    name: "write-to-copy",
    pack: Pack::Numpy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Avoid writing through a fancy-indexed, flattened, astype, or copied array.",
};

pub fn check(checker: &mut Checker<'_>, sub: &ExprSubscript) {
    if !sub.ctx.is_store()
        || !matches!(
            checker.semantic().current_statement(),
            Stmt::Assign(_) | Stmt::AugAssign(_)
        )
    {
        return;
    }

    match sub.value.as_ref() {
        Expr::Subscript(inner) => check_chained_subscript(checker, sub, inner),
        Expr::Call(call) => check_copy_method_subscript(checker, sub, call),
        _ => {}
    }
}

fn check_chained_subscript(
    checker: &mut Checker<'_>,
    outer: &ExprSubscript,
    inner: &ExprSubscript,
) {
    if contains_string(&outer.value) || contains_string(&outer.slice) {
        return;
    }
    if !is_copying_index(checker, &inner.slice) {
        return;
    }
    let x = checker.slice(&*inner.value);
    let a = checker.slice(&*inner.slice);
    checker.report(
        &RULE,
        outer.range(),
        format!(
            "{x}[{a}] is a copy, because the index is a mask or a list of positions, so this write never reaches {x}. Index {x} once, with the two selections combined."
        ),
    );
}

fn check_copy_method_subscript(
    checker: &mut Checker<'_>,
    outer: &ExprSubscript,
    call: &ruff_python_ast::ExprCall,
) {
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return;
    };
    let method = attr.attr.as_str();
    if !matches!(method, "astype" | "copy" | "flatten") || numpy_attr(checker, &call.func).is_some()
    {
        return;
    }
    let x_range = parenthesized_range(attr.value.as_ref().into(), attr.into(), checker.tokens())
        .unwrap_or_else(|| attr.value.range());
    let x = checker.slice(x_range);

    if method == "flatten" {
        checker.report(
            &RULE,
            outer.range(),
            format!(
                "{x}.flatten() returns a copy, so this write never reaches {x}. Write to {x} itself."
            ),
        );
        return;
    }

    let b = checker.slice(&*outer.slice);
    let delete_range = TextRange::new(x_range.end(), call.end());
    let has_outer_parens =
        parenthesized_range(call.func.as_ref().into(), call.into(), checker.tokens()).is_some()
            || parenthesized_range(outer.value.as_ref().into(), outer.into(), checker.tokens())
                .is_some();
    let fix = (!has_outer_parens && !has_comment(checker, delete_range))
        .then(|| Fix::unsafe_edit(Edit::range_deletion(delete_range)));
    checker.report_full(
        &RULE,
        RULE.severity,
        outer.range(),
        format!(
            "{x}.{method}() returns a copy, so this write never reaches {x}. Write to {x} itself, as in {x}[{b}]."
        ),
        fix,
    );
}

fn contains_string(expr: &Expr) -> bool {
    any_over_expr(expr, |e| {
        matches!(e, Expr::StringLiteral(_) | Expr::FString(_))
    })
}

fn is_copying_index(checker: &Checker<'_>, expr: &Expr) -> bool {
    match expr {
        Expr::Compare(_) | Expr::List(_) | Expr::ListComp(_) => true,
        Expr::UnaryOp(unary) => unary.op == UnaryOp::Invert,
        Expr::BinOp(bin) => {
            matches!(
                bin.op,
                Operator::BitAnd | Operator::BitOr | Operator::BitXor
            ) && (is_copying_index(checker, &bin.left) || is_copying_index(checker, &bin.right))
        }
        Expr::Call(call) => is_copying_call(checker, call),
        _ => false,
    }
}

fn is_copying_call(checker: &Checker<'_>, call: &ruff_python_ast::ExprCall) -> bool {
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return false;
    };
    let name = attr.attr.as_str();
    if matches!(name, "nonzero" | "argsort") {
        return true;
    }
    numpy_attr(checker, &call.func).is_some()
        && matches!(
            name,
            "isnan"
                | "isfinite"
                | "isinf"
                | "isin"
                | "isclose"
                | "logical_and"
                | "logical_or"
                | "logical_not"
                | "logical_xor"
                | "where"
                | "flatnonzero"
                | "argwhere"
                | "unique"
                | "arange"
                | "array"
                | "asarray"
        )
}
