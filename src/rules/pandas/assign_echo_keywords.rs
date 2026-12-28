use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Keyword, Stmt, StmtAssign};
use ruff_python_semantic::BindingKind;
use ruff_python_trivia::indentation_at_offset;
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{binds_or_suspends, enclosing_suite, has_comment, is_name, range_in_parent};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/assign-echo-keywords",
    name: "assign-echo-keywords",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Write each expression in `.assign(...)` instead of three or more `name=name`.",
};

/// Check a call to `assign`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let echoes: Vec<&Keyword> = call
        .arguments
        .keywords
        .iter()
        .filter(|keyword| {
            keyword
                .arg
                .as_deref()
                .is_some_and(|name| is_name(&keyword.value, name))
        })
        .collect();
    if echoes.len() < 3 {
        return;
    }
    let fix = inline_values(checker, call, &echoes);
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "This assign call passes three or more local variables as name=name keywords. Inline each \
         expression.",
        fix,
    );
}

/// Move the value of each local variable into the call and delete the variable.
///
/// Only variables that the statements right before the call assign, and that nothing else reads,
/// can go.
fn inline_values<'a>(
    checker: &Checker<'a>,
    call: &'a ExprCall,
    echoes: &[&'a Keyword],
) -> Option<Fix> {
    let semantic = checker.semantic();
    let statement = semantic.current_statement();
    if !semantic.current_scope().kind.is_function() || statement.is_while_stmt() {
        return None;
    }
    let suite = enclosing_suite(checker, statement, semantic.current_statement_id()?)?;
    let position = suite
        .iter()
        .position(|sibling| sibling.range() == statement.range())?;
    let assignments = suite.get(position.checked_sub(echoes.len())?..position)?;
    let moved = TextRange::new(assignments.first()?.start(), statement.start());
    if has_comment(checker, moved) {
        return None;
    }

    let mut values = Vec::with_capacity(echoes.len());
    for echo in echoes {
        let assign = assignments
            .iter()
            .filter_map(Stmt::as_assign_stmt)
            .find(|assign| {
                matches!(
                    assign.targets.as_slice(),
                    [Expr::Name(target)] if is_name(&echo.value, target.id.as_str())
                )
            })?;
        if !is_read_once(checker, &echo.value) || binds_or_suspends(&assign.value) {
            return None;
        }
        values.push((echo.value.range(), value_source(checker, assign)));
    }

    let mut edits = one_argument_per_line(checker, call, statement, &values)
        .map_or_else(
            || {
                values
                    .into_iter()
                    .map(|(range, value)| Edit::range_replacement(value, range))
                    .collect()
            },
            |edit| vec![edit],
        )
        .into_iter();
    Some(Fix::unsafe_edits(
        edits.next()?,
        edits.chain([Edit::range_deletion(moved)]),
    ))
}

/// Returns `true` if the current scope assigns the variable once and reads it only here.
fn is_read_once(checker: &Checker<'_>, variable: &Expr) -> bool {
    let semantic = checker.semantic();
    let Expr::Name(name) = variable else {
        return false;
    };
    let mut bindings = semantic
        .current_scope()
        .get_all(name.id.as_str())
        .map(|id| semantic.binding(id));
    let (Some(binding), None) = (bindings.next(), bindings.next()) else {
        return false;
    };
    let mut reads = binding.references();
    matches!(binding.kind, BindingKind::Assignment)
        && reads
            .next()
            .is_some_and(|id| semantic.reference(id).range() == name.range())
        && reads.next().is_none()
}

fn value_source(checker: &Checker<'_>, assign: &StmtAssign) -> String {
    let range = range_in_parent(checker, &assign.value, assign.into());
    let source = checker.slice(range);
    let is_bare_tuple = range == assign.value.range()
        && matches!(assign.value.as_ref(), Expr::Tuple(tuple) if !tuple.parenthesized);
    if is_bare_tuple {
        format!("({source})")
    } else {
        source.to_string()
    }
}

/// Lay out a call that was on one line with one argument on each line.
fn one_argument_per_line(
    checker: &Checker<'_>,
    call: &ExprCall,
    statement: &Stmt,
    values: &[(TextRange, String)],
) -> Option<Edit> {
    if checker.slice(&call.arguments).contains(['\n', '\r']) {
        return None;
    }
    let indentation = indentation_at_offset(statement.start(), checker.source())?;
    let newline = checker.stylist().line_ending().as_str();
    let mut text = format!("({newline}");
    for argument in call.arguments.iter_source_order() {
        text.push_str(indentation);
        text.push_str(checker.stylist().indentation());
        let inlined = argument.as_keyword().and_then(|keyword| {
            let (_, value) = values
                .iter()
                .find(|(range, _)| *range == keyword.value.range())?;
            Some((keyword.arg.as_deref()?, value))
        });
        if let Some((name, value)) = inlined {
            text.push_str(name);
            text.push('=');
            text.push_str(value);
        } else {
            text.push_str(checker.slice(argument.range()));
        }
        text.push(',');
        text.push_str(newline);
    }
    text.push_str(indentation);
    text.push(')');
    Some(Edit::range_replacement(text, call.arguments.range()))
}
