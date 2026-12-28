use std::fmt::Write as _;

use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Arguments, Expr, ExprCall};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, is_column, is_mask, is_repeatable_receiver, isolated_module_member, qualified_in,
    range_in_parent, report_rewrite,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/nested-np-where",
    name: "nested-np-where",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use `Series.case_when` instead of `np.where` inside `np.where`.",
};

/// Check `np.where(a < 20, "low", np.where(a < 70, "mid", "high"))`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE)
        || call.arguments.args.len() != 3
        || !call.arguments.keywords.is_empty()
        || !is_np_where(checker, &call.func)
        || !call
            .arguments
            .args
            .iter()
            .any(|argument| where_call(checker, argument).is_some())
    {
        return;
    }
    // The fix of the outer call replaces this one too.
    let is_inner = checker
        .semantic()
        .current_expression_parent()
        .is_some_and(|parent| where_call(checker, parent).is_some());
    let rewrite = if is_inner {
        None
    } else {
        case_when(checker, call)
    };
    report_rewrite(
        checker,
        &RULE,
        call,
        "Nested np.where reads inside out and builds an array per level. Use Series.case_when, or \
         pd.cut for numeric bins."
            .to_string(),
        rewrite,
    );
}

fn is_np_where<'a>(checker: &Checker<'a>, function: &'a Expr) -> bool {
    qualified_in(checker, function, "numpy")
        .is_some_and(|name| matches!(name.segments(), ["numpy", "where"]))
}

fn where_call<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a ExprCall> {
    expr.as_call_expr()
        .filter(|call| is_np_where(checker, &call.func))
}

/// `pd.Series("high", index=df.index).case_when([(df["a"] < 20, "low"), (df["a"] < 70, "mid")])`.
fn case_when<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> Option<Rewrite> {
    let mut cases = String::new();
    let mut rows = None;
    let mut arguments = &call.arguments;
    let default = loop {
        let ([condition, value, other], []) =
            (arguments.args.as_ref(), arguments.keywords.as_ref())
        else {
            return None;
        };
        // Every condition must have the index that the result gets.
        let source = checker.slice(rows_of(checker, condition)?);
        if *rows.get_or_insert(source) != source || has_np_where(checker, value) {
            return None;
        }
        let separator = if cases.is_empty() { "" } else { ", " };
        write!(
            cases,
            "{separator}({}, {})",
            argument_source(checker, condition, arguments),
            argument_source(checker, value, arguments)
        )
        .ok()?;
        match where_call(checker, other) {
            Some(inner) => arguments = &inner.arguments,
            None if has_np_where(checker, other) => return None,
            None => break argument_source(checker, other, arguments),
        }
    };
    let (series, import) = isolated_module_member(checker, "pandas", "pd", "Series")?;
    Some(Rewrite {
        text: format!(
            "{series}({default}, index={}.index).case_when([{cases}])",
            rows?
        ),
        import,
    })
}

fn has_np_where<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    expr.is_starred_expr()
        || any_over_expr(expr, |inner| {
            matches!(
                inner,
                Expr::Call(call) if matches!(
                    checker.semantic().resolve_qualified_name(&call.func),
                    Some(name) if matches!(name.segments(), ["numpy", "where"])
                )
            )
        })
}

fn argument_source<'a>(checker: &Checker<'a>, argument: &Expr, arguments: &Arguments) -> &'a str {
    checker.slice(range_in_parent(checker, argument, arguments.into()))
}

/// The frame or column that gives a condition its index: `df` for `df["a"] < 20`, and `a` for
/// `a < 20` after `a = df["a"]`.
///
/// Any other name can be a `NumPy` array, which has no index.
fn rows_of<'a>(checker: &Checker<'a>, condition: &'a Expr) -> Option<&'a Expr> {
    match condition {
        Expr::Subscript(subscript) => (is_column(condition)
            && is_repeatable_receiver(&subscript.value))
        .then_some(&*subscript.value),
        Expr::Name(_) => checker
            .all_assignments_match(condition, is_column)
            .then_some(condition),
        Expr::Compare(compare) => match compare.operands.as_ref() {
            [left, right] => rows_of(checker, left).or_else(|| rows_of(checker, right)),
            _ => None,
        },
        Expr::BinOp(binary) => {
            rows_of(checker, &binary.left).or_else(|| rows_of(checker, &binary.right))
        }
        Expr::UnaryOp(unary) => rows_of(checker, &unary.operand),
        Expr::Call(call) if is_mask(condition) => match &*call.func.as_attribute_expr()?.value {
            Expr::Attribute(accessor) if accessor.attr.as_str() == "str" => {
                rows_of(checker, &accessor.value)
            }
            receiver => rows_of(checker, receiver),
        },
        _ => None,
    }
}
