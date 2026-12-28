use ruff_python_ast::{Expr, helpers::any_over_expr};
use ruff_text_size::Ranged;
use std::fmt::Write;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/comprehension-merges-dicts",
    name: "comprehension-merges-dicts",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Expand comprehensions that merge dictionaries for each item.",
};

const MESSAGE: &str = "This comprehension merges dicts with ** for every item. Write a loop that builds each item and fills it with update().";

pub fn check(checker: &mut Checker<'_>, expr: &Expr) {
    if !any_over_expr(expr, |node| match node {
        Expr::Dict(d) => d
            .items
            .iter()
            .any(|entry| entry.key.is_none() && !entry.value.is_dict_comp_expr()),
        Expr::Call(c) => c
            .arguments
            .keywords
            .iter()
            .any(|kw| kw.arg.is_none() && !kw.value.is_dict_comp_expr()),
        _ => false,
    }) {
        return;
    }
    let fix = super::expand_loop(checker, expr, "rows", write_row);
    checker.report_full(&RULE, RULE.severity, expr.range(), MESSAGE, fix);
}

fn write_row(
    checker: &Checker<'_>,
    out: &mut String,
    prefix: &str,
    value: &Expr,
) -> Option<String> {
    let dict = value.as_dict_expr()?;
    if !super::free_local(checker, "row") {
        return None;
    }
    let split = dict.items.iter().position(|item| item.key.is_none())?;
    out.push_str("row = {");
    for (idx, item) in dict.items[..split].iter().enumerate() {
        if idx != 0 {
            out.push_str(", ");
        }
        write!(
            out,
            "{}: {}",
            super::render(checker, item.key.as_ref()?),
            super::render(checker, &item.value)
        )
        .ok()?;
    }
    out.push('}');
    for item in &dict.items[split..] {
        let value = super::render(checker, &item.value);
        if let Some(key) = &item.key {
            write!(
                out,
                "{prefix}row[{}] = {value}",
                super::render(checker, key)
            )
            .ok()?;
        } else {
            write!(out, "{prefix}row.update({value})").ok()?;
        }
    }
    out.push_str(prefix);
    Some("row".to_owned())
}
