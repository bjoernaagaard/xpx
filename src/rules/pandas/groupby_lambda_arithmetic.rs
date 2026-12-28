use ruff_python_ast::{Expr, ExprCall, Operator};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    Rewrite, column_expression, has_comment, is_name, is_repeatable, method_call,
    method_without_arguments, receiver_source, report_rewrite, single_index, single_parameter,
    value_range,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/groupby-lambda-arithmetic",
    name: "groupby-lambda-arithmetic",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use `transform` with a named method and do the arithmetic on the whole column.",
};

/// What the lambda does with each group.
#[derive(Clone, Copy)]
enum Arithmetic<'a> {
    /// `v / v.sum()`
    Share,
    /// `(v - v.mean()) / v.std()`
    Score,
    /// `v.fillna(v.mean())`
    Fill,
    /// `v - v.mean()`
    Subtract(&'a str),
    /// `v / v.max()`
    Divide(&'a str),
    /// `(v - v.min()) / (v.max() - v.min())`
    Scale,
}

/// Check a call to `transform`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let (Expr::Attribute(transform), [Expr::Lambda(lambda)], []) = (
        call.func.as_ref(),
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return;
    };
    let Some(arithmetic) =
        single_parameter(lambda).and_then(|group| Arithmetic::from_body(&lambda.body, group))
    else {
        return;
    };
    let Some(column) = GroupedColumn::from_expr(checker, &transform.value) else {
        if matches!(arithmetic, Arithmetic::Scale) {
            checker.report(
                &RULE,
                call.range(),
                "This lambda runs in Python once per group. Take the group minimum and maximum \
                 with transform(\"min\") and transform(\"max\") and scale the whole column.",
            );
        }
        return;
    };
    let grouped = receiver_source(checker, call);
    let text = arithmetic.on_column(&column.source, grouped);
    let message = arithmetic.message(&text);
    let writes_groupby_once = !matches!(arithmetic, Arithmetic::Score | Arithmetic::Scale);
    let can_fix = column.is_repeatable
        && (writes_groupby_once || column.has_repeatable_keys)
        && !has_comment(checker, call.range());
    let rewrite = can_fix.then(|| {
        Rewrite::from(if matches!(arithmetic, Arithmetic::Fill) {
            text
        } else {
            column_expression(checker, call, &lambda.body, text)
        })
    });
    report_rewrite(checker, &RULE, call, message, rewrite);
}

/// `df.groupby("k")["w"]`.
struct GroupedColumn {
    /// `df["w"]`
    source: String,
    is_repeatable: bool,
    has_repeatable_keys: bool,
}

impl GroupedColumn {
    fn from_expr(checker: &Checker<'_>, grouped: &Expr) -> Option<Self> {
        let (groupby, column) = single_index(grouped)?;
        let (groupby, keys) = method_call(groupby)?;
        (groupby.attr.as_str() == "groupby").then(|| Self {
            source: format!(
                "{}[{}]",
                checker.slice(value_range(checker, groupby)),
                checker.slice(column)
            ),
            is_repeatable: is_repeatable(&groupby.value) && is_repeatable(column),
            has_repeatable_keys: keys
                .iter_source_order()
                .all(|argument| is_repeatable(argument.value())),
        })
    }
}

impl<'a> Arithmetic<'a> {
    fn from_body(body: &'a Expr, group: &str) -> Option<Self> {
        let is_group = |expr: &Expr| is_name(expr, group);
        let reduction = |expr: &'a Expr| {
            method_without_arguments(expr)
                .filter(|(reduced, _)| is_group(reduced))
                .map(|(_, method)| method)
        };
        let Expr::BinOp(binary) = body else {
            let (fillna, arguments) = method_call(body)?;
            let ([value], []) = (arguments.args.as_ref(), arguments.keywords.as_ref()) else {
                return None;
            };
            return (fillna.attr.as_str() == "fillna"
                && is_group(&fillna.value)
                && reduction(value) == Some("mean"))
            .then_some(Self::Fill);
        };
        if is_group(&binary.left) {
            return match (binary.op, reduction(&binary.right)?) {
                (Operator::Div, "sum") => Some(Self::Share),
                (Operator::Div, method @ ("mean" | "median" | "min" | "max" | "std" | "count")) => {
                    Some(Self::Divide(method))
                }
                (Operator::Sub, method @ ("mean" | "median" | "min" | "max")) => {
                    Some(Self::Subtract(method))
                }
                _ => None,
            };
        }
        let Expr::BinOp(deviation) = binary.left.as_ref() else {
            return None;
        };
        if binary.op != Operator::Div || deviation.op != Operator::Sub || !is_group(&deviation.left)
        {
            return None;
        }
        match (reduction(&deviation.right)?, binary.right.as_ref()) {
            ("mean", deviation) if reduction(deviation) == Some("std") => Some(Self::Score),
            ("min", Expr::BinOp(spread))
                if spread.op == Operator::Sub
                    && reduction(&spread.left) == Some("max")
                    && reduction(&spread.right) == Some("min") =>
            {
                Some(Self::Scale)
            }
            _ => None,
        }
    }

    /// Source of the arithmetic on the whole `column`, with the groupby `grouped`.
    fn on_column(self, column: &str, grouped: &str) -> String {
        let per_group = |method: &str| format!("{grouped}.transform(\"{method}\")");
        match self {
            Self::Share => format!("{column} / {}", per_group("sum")),
            Self::Score => format!("({column} - {}) / {}", per_group("mean"), per_group("std")),
            Self::Fill => format!("{column}.fillna({})", per_group("mean")),
            Self::Subtract(method) => format!("{column} - {}", per_group(method)),
            Self::Divide(method) => format!("{column} / {}", per_group(method)),
            Self::Scale => format!(
                "({column} - {low}) / ({high} - {low})",
                low = per_group("min"),
                high = per_group("max")
            ),
        }
    }

    fn message(self, text: &str) -> String {
        match self {
            Self::Share => {
                "Divide the column by transform(\"sum\") instead. A lambda in transform \
                            runs in Python once per group."
                    .to_string()
            }
            Self::Score => "Compute the z-score from transform(\"mean\") and transform(\"std\") \
                            instead. A lambda in transform runs in Python once per group."
                .to_string(),
            Self::Fill => "Fill the gaps from transform(\"mean\") instead. A lambda in transform \
                           runs in Python once per group."
                .to_string(),
            Self::Subtract(_) => "This lambda runs in Python once per group. Subtract the group \
                                  value from the whole column."
                .to_string(),
            Self::Divide(_) => {
                "This lambda runs in Python once per group. Divide the whole column \
                                by the group value."
                    .to_string()
            }
            Self::Scale => format!(
                "This lambda runs in Python once per group. Take the group minimum and maximum \
                 with transform(\"min\") and transform(\"max\") and scale the whole column, as in \
                 {text}."
            ),
        }
    }
}
