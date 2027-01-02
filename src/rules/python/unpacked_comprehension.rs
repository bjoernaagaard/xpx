use std::fmt::Write;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::{any_over_body, any_over_expr};
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::whitespace::indentation;
use ruff_python_ast::{Expr, ExprDict, Stmt};
use ruff_python_semantic::ScopeKind;
use ruff_source_file::LineRanges;
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/unpacked-comprehension",
    name: "unpacked-comprehension",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Build a dict and populate computed keys in a loop instead of unpacking a dict comprehension.",
};

const MESSAGE: &str = "This dict literal unpacks a comprehension with **. Build the dict first and add the computed keys in a loop, or give the comprehension a name.";

pub fn check(checker: &mut Checker<'_>, dict: &ExprDict) {
    let mut emitted_fix = false;
    for item in &dict.items {
        if item.key.is_some() || !matches!(item.value, Expr::DictComp(_)) {
            continue;
        }
        let span = splat_range(checker, dict.range(), item.value.range());
        let fix = if emitted_fix {
            None
        } else {
            let candidate = expand_dict_fix(checker, dict);
            if candidate.is_some() {
                emitted_fix = true;
            }
            candidate
        };
        checker.report_full(&RULE, RULE.severity, span, MESSAGE, fix);
    }
}

fn splat_range(checker: &Checker<'_>, dict_range: TextRange, value_range: TextRange) -> TextRange {
    let before = TextRange::new(dict_range.start(), value_range.start());
    if let Some(star) = checker
        .tokens()
        .in_range(before)
        .iter()
        .rev()
        .find(|t| t.kind() == TokenKind::DoubleStar)
    {
        TextRange::new(star.start(), value_range.end())
    } else {
        value_range
    }
}

fn expand_dict_fix(checker: &Checker<'_>, dict: &ExprDict) -> Option<Fix> {
    let ScopeKind::Function(func) = checker.semantic().current_scope().kind else {
        return None;
    };
    let stmt = checker.semantic().current_statement();
    let (target_name, lhs_prefix) = match stmt {
        Stmt::Assign(assign)
            if assign.targets.len() == 1 && assign.value.range() == dict.range() =>
        {
            let Expr::Name(name) = &assign.targets[0] else {
                return None;
            };
            (name.id.as_str(), name.id.as_str().to_owned())
        }
        Stmt::AnnAssign(ann)
            if ann
                .value
                .as_deref()
                .is_some_and(|v| v.range() == dict.range()) =>
        {
            let Expr::Name(name) = ann.target.as_ref() else {
                return None;
            };
            (
                name.id.as_str(),
                format!("{}: {}", name.id, super::render(checker, &ann.annotation)),
            )
        }
        _ => return None,
    };

    if checker.indexer().comment_ranges().intersects(stmt.range())
        || dict.items.iter().any(|item| {
            item.key
                .as_ref()
                .is_some_and(|k| any_over_expr(k, Expr::is_named_expr))
                || any_over_expr(&item.value, Expr::is_named_expr)
        })
    {
        return None;
    }

    // Refuse if target_name is used anywhere before this assignment or inside the dict literal.
    if any_over_body(&func.body, |e| {
        matches!(
            e,
            Expr::Name(n)
                if n.id.as_str() == target_name
                    && (n.start() < stmt.start() || dict.range().contains_range(n.range()))
        )
    }) {
        return None;
    }

    // Refuse expansion when another statement or non-whitespace shares the assignment's physical lines.
    let source = checker.source();
    let line_start = source.line_start(stmt.start());
    let line_end = source.line_end(stmt.end());
    let before = &source[usize::from(line_start)..usize::from(stmt.start())];
    let after = &source[usize::from(stmt.end())..usize::from(line_end)];
    if !before.bytes().all(|b| matches!(b, b' ' | b'\t'))
        || !after.bytes().all(|b| matches!(b, b' ' | b'\t'))
    {
        return None;
    }

    let indent = indentation(source, stmt)?;
    let nl = checker.stylist().line_ending().as_str();
    let base_prefix = format!("{nl}{indent}");

    let first_comp_idx = dict
        .items
        .iter()
        .position(|i| i.key.is_none() && matches!(i.value, Expr::DictComp(_)))?;

    let mut out = format!("{lhs_prefix} = {{");
    for (idx, item) in dict.items[..first_comp_idx].iter().enumerate() {
        if idx > 0 {
            out.push_str(", ");
        }
        if let Some(key) = &item.key {
            write!(
                out,
                "{}: {}",
                super::render(checker, key),
                super::render(checker, &item.value)
            )
            .ok()?;
        } else {
            write!(out, "**{}", super::render(checker, &item.value)).ok()?;
        }
    }
    out.push('}');

    append_expanded_items(
        checker,
        &dict.items[first_comp_idx..],
        target_name,
        &base_prefix,
        &mut out,
    )?;

    Some(Fix::unsafe_edit(Edit::range_replacement(out, stmt.range())))
}

fn append_expanded_items(
    checker: &Checker<'_>,
    items: &[ruff_python_ast::DictItem],
    target_name: &str,
    base_prefix: &str,
    out: &mut String,
) -> Option<()> {
    for item in items {
        if let Some(key) = &item.key {
            if !super::is_pure_atom(key) && !super::is_pure_atom(&item.value) {
                return None;
            }
            write!(
                out,
                "{base_prefix}{target_name}[{}] = {}",
                super::render(checker, key),
                super::render(checker, &item.value)
            )
            .ok()?;
        } else if let Expr::DictComp(comp) = &item.value {
            let comp_key = comp.key.as_deref()?;
            if !super::is_pure_atom(comp_key) && !super::is_pure_atom(&comp.value) {
                return None;
            }
            let mut prefix = base_prefix.to_owned();
            for generator in &comp.generators {
                super::write_generator(checker, out, &mut prefix, generator, comp.range())?;
            }
            write!(
                out,
                "{prefix}{target_name}[{}] = {}",
                super::render(checker, comp_key),
                super::render(checker, &comp.value)
            )
            .ok()?;
        } else {
            write!(
                out,
                "{base_prefix}{target_name}.update({})",
                super::render(checker, &item.value)
            )
            .ok()?;
        }
    }
    Some(())
}
