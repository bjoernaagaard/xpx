use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::{Expr, ExprCall};
use ruff_python_trivia::{SimpleTokenKind, SimpleTokenizer};
use ruff_text_size::{TextRange, TextSize};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{Rewrite, receiver_source, report_rewrite};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/aggregate-then-merge-back",
    name: "aggregate-then-merge-back",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace a groupby aggregate merged back onto its own frame with `transform`.",
};

/// Aggregations that `GroupBy.transform` accepts by name.
const AGGREGATES: &[&str] = &[
    "count", "first", "last", "max", "mean", "median", "min", "nunique", "prod", "sem", "size",
    "std", "sum", "var",
];

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return;
    };
    let (frame, mapped_column) = match (attr.attr.as_str(), attr.value.as_ref()) {
        ("merge", frame) => (frame, None),
        ("map", Expr::Subscript(column)) => (column.value.as_ref(), Some(column.slice.as_ref())),
        _ => return,
    };
    let groups_frame = |expr: &Expr| is_groupby_of(expr, frame);
    if !call
        .arguments
        .iter_source_order()
        .any(|argument| any_over_expr(argument.value(), groups_frame))
    {
        return;
    }

    let rewrite = match mapped_column {
        Some(column) => transform_for_map(checker, call, frame, column),
        None => assign_for_merge(checker, call, frame),
    };
    report_rewrite(
        checker,
        &RULE,
        call,
        "transform returns the group result on every row, so the merge is not needed. Write \
         df.groupby(key)[col].transform(\"sum\")."
            .to_string(),
        rewrite.map(Rewrite::from),
    );
}

fn is_groupby_of(expr: &Expr, frame: &Expr) -> bool {
    matches!(
        expr,
        Expr::Call(call) if matches!(
            call.func.as_ref(),
            Expr::Attribute(attr) if attr.attr.as_str() == "groupby"
                && ComparableExpr::from(attr.value.as_ref()) == ComparableExpr::from(frame)
        )
    )
}

/// `frame.groupby(key)[column].aggregate()` with literal labels.
struct GroupAggregate<'a> {
    key: &'a Expr,
    column: &'a Expr,
    aggregate: &'a str,
}

impl<'a> GroupAggregate<'a> {
    fn parse(expr: &'a Expr, frame: &Expr) -> Option<Self> {
        let (grouped, aggregate) = method_without_arguments(expr)?;
        let Expr::Subscript(selection) = grouped else {
            return None;
        };
        let Expr::Call(groupby) = selection.value.as_ref() else {
            return None;
        };
        let [key] = groupby.arguments.args.as_ref() else {
            return None;
        };
        (AGGREGATES.contains(&aggregate)
            && groupby.arguments.keywords.is_empty()
            && is_groupby_of(&selection.value, frame)
            && is_label_or_labels(key)
            && selection.slice.is_string_literal_expr())
        .then_some(Self {
            key,
            column: &selection.slice,
            aggregate,
        })
    }

    fn transform(&self, checker: &Checker<'_>, frame: &str) -> String {
        format!(
            "{frame}.groupby({})[{}].transform(\"{}\")",
            checker.slice(self.key),
            checker.slice(self.column),
            self.aggregate
        )
    }
}

/// `df["k"].map(df.groupby("k")["b"].sum())` -> `df.groupby("k")["b"].transform("sum")`.
fn transform_for_map<'a>(
    checker: &Checker<'a>,
    call: &'a ExprCall,
    frame: &'a Expr,
    column: &'a Expr,
) -> Option<String> {
    let ([lookup], []) = (
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return None;
    };
    let group = GroupAggregate::parse(lookup, frame)?;
    (ComparableExpr::from(group.key) == ComparableExpr::from(column))
        .then(|| group.transform(checker, checker.slice(frame)))
}

/// `df.merge(df.groupby("k")["b"].sum().rename("total").reset_index(), on="k", how="left")` ->
/// `df.assign(total=lambda frame: frame.groupby("k")["b"].transform("sum"))`.
///
/// Any other join drops rows or renames columns, so it keeps the diagnostic without a fix.
fn assign_for_merge<'a>(
    checker: &Checker<'a>,
    call: &'a ExprCall,
    frame: &'a Expr,
) -> Option<String> {
    let [right] = call.arguments.args.as_ref() else {
        return None;
    };
    let (aggregated, name) = named_aggregate(right)?;
    let group = GroupAggregate::parse(aggregated, frame)?;

    let mut is_left_join = false;
    let mut joins_on_key = false;
    for keyword in &call.arguments.keywords {
        match (keyword.arg.as_deref()?, &keyword.value) {
            ("how", Expr::StringLiteral(how)) if how.value.to_str() == "left" => {
                is_left_join = true;
            }
            ("on", on) if ComparableExpr::from(on) == ComparableExpr::from(group.key) => {
                joins_on_key = true;
            }
            ("validate", Expr::StringLiteral(relation))
                if matches!(relation.value.to_str(), "many_to_one" | "m:1") => {}
            _ => return None,
        }
    }
    (is_left_join && joins_on_key && is_identifier(name)).then(|| {
        format!(
            "{}.assign({name}=lambda frame: {})",
            receiver_source(checker, call),
            group.transform(checker, "frame")
        )
    })
}

/// Split `<aggregate>.rename("total")`, `<aggregate>.rename("total").reset_index()` or
/// `<aggregate>.reset_index(name="total")` into the aggregate and its new name.
fn named_aggregate(expr: &Expr) -> Option<(&Expr, &str)> {
    let series = match method_without_arguments(expr) {
        Some((series, "reset_index")) => series,
        _ => expr,
    };
    let Expr::Call(call) = series else {
        return None;
    };
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return None;
    };
    let name = match (
        attr.attr.as_str(),
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) {
        ("rename", [name], []) => name,
        ("reset_index", [], [keyword]) if keyword.arg.as_deref() == Some("name") => &keyword.value,
        _ => return None,
    };
    let Expr::StringLiteral(name) = name else {
        return None;
    };
    Some((&attr.value, name.value.to_str()))
}

fn method_without_arguments(expr: &Expr) -> Option<(&Expr, &str)> {
    let Expr::Call(call) = expr else {
        return None;
    };
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return None;
    };
    call.arguments
        .is_empty()
        .then_some((attr.value.as_ref(), attr.attr.as_str()))
}

fn is_label_or_labels(expr: &Expr) -> bool {
    match expr {
        Expr::StringLiteral(_) => true,
        Expr::List(list) => list.elts.iter().all(Expr::is_string_literal_expr),
        _ => false,
    }
}

/// Returns `true` if `name` can be a keyword argument.
fn is_identifier(name: &str) -> bool {
    let Ok(length) = TextSize::try_from(name.len()) else {
        return false;
    };
    let range = TextRange::up_to(length);
    SimpleTokenizer::new(name, range)
        .next()
        .is_some_and(|token| token.kind == SimpleTokenKind::Name && token.range == range)
        && !matches!(name, "True" | "False" | "None")
}
