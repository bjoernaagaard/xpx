use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Expr, ExprCall, ExprSubscript, Number, Operator};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, can_write_receiver, column_expression, is_arithmetic, is_name, is_string_subscript,
    range_in_parent, receiver_source, report_rewrite, single_parameter, substitute,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/apply-axis-1",
    name: "apply-axis-1",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Compute on whole columns instead of calling a function per row with `axis=1`.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return;
    };
    let Some(axis) = call.arguments.find_keyword("axis") else {
        return;
    };
    if !is_row_axis(&axis.value) {
        return;
    }
    let method = attr.attr.as_str();
    if method == "apply" {
        let rewrite = rewrite_row_arithmetic(checker, call, &attr.value);
        report_rewrite(
            checker,
            &RULE,
            call,
            "apply(axis=1) calls a Python function once per row. Compute on whole columns \
             instead, such as df[\"a\"] + df[\"b\"]."
                .to_string(),
            rewrite.map(Rewrite::from),
        );
    } else if call.arguments.args.first().is_some_and(is_row_function) {
        checker.report(
            &RULE,
            call.range(),
            format!(
                "{method} with axis=1 calls the function once per row in Python. Compute on whole \
                 columns instead, such as df[\"a\"] + \"_\" + df[\"b\"]."
            ),
        );
    }
}

fn is_row_axis(value: &Expr) -> bool {
    match value {
        Expr::NumberLiteral(number) => {
            matches!(&number.value, Number::Int(int) if int.as_u8() == Some(1))
        }
        Expr::StringLiteral(text) => text.value.to_str() == "columns",
        _ => false,
    }
}

/// A lambda or `"_".join`. A named method such as `"sum"` already runs on whole columns.
fn is_row_function(function: &Expr) -> bool {
    match function {
        Expr::Lambda(_) => true,
        Expr::Attribute(attr) => attr.attr.as_str() == "join",
        _ => false,
    }
}

/// `df.apply(lambda r: r["a"] + r["b"], axis=1)` -> `df["a"] + df["b"]`.
fn rewrite_row_arithmetic<'a>(
    checker: &Checker<'a>,
    call: &'a ExprCall,
    frame: &'a Expr,
) -> Option<String> {
    let ([Expr::Lambda(lambda)], [_axis]) = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return None;
    };
    let row = single_parameter(lambda)?;
    let body = lambda.body.as_ref();
    if !matches!(
        frame,
        Expr::Name(_) | Expr::Attribute(_) | Expr::Subscript(_)
    ) || !body.is_bin_op_expr()
        || formats_text(body)
        || !is_arithmetic(body, &|expr| {
            expr.is_string_literal_expr() || row_column(expr, row).is_some()
        })
    {
        return None;
    }

    let frame_source = receiver_source(checker, call);
    let (text, uses) = substitute(checker, body, |expr| {
        let column = row_column(expr, row)?;
        let value_end = range_in_parent(checker, &column.value, column.into()).end();
        let label = checker.slice(TextRange::new(value_end, column.end()));
        Some(format!("{frame_source}{label}"))
    });
    can_write_receiver(frame, uses).then(|| column_expression(checker, call, body, text))
}

fn row_column<'e>(expr: &'e Expr, row: &str) -> Option<&'e ExprSubscript> {
    match expr {
        Expr::Subscript(subscript)
            if is_string_subscript(expr) && is_name(&subscript.value, row) =>
        {
            Some(subscript)
        }
        _ => None,
    }
}

/// `"%s" % row["a"]` formats one value, and on a column it formats the whole column at once.
fn formats_text(expr: &Expr) -> bool {
    any_over_expr(expr, |inner| {
        matches!(
            inner,
            Expr::BinOp(binary) if binary.op == Operator::Mod
                && binary.left.is_string_literal_expr()
        )
    })
}
