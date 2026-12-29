use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_python_trivia::indentation_at_offset;
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    enclosing_suite, has_comment, is_name, mentions_name, method_suffix_range, value_range,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/reassign-ladder",
    name: "reassign-ladder",
    pack: Pack::Pandas,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Write one method chain instead of assigning a frame from itself line after line.",
};

/// Check the first of three or more statements such as `df = df.dropna()`.
pub fn check<'a>(checker: &mut Checker<'a>, statement: &'a Stmt) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let Some(first) = Step::from_statement(statement) else {
        return;
    };
    let semantic = checker.semantic();
    let Some(id) = semantic.current_statement_id() else {
        return;
    };
    let Some(suite) = enclosing_suite(checker, statement, id) else {
        return;
    };
    let is_top_level = semantic.parent_statement(id).is_none();
    let follows = |before: &Step<'a>, after: &Step<'a>| {
        let between = TextRange::new(before.statement.end(), after.statement.start());
        before.frame == after.frame && !(is_top_level && has_cell_marker(checker, between))
    };
    if suite
        .previous_sibling()
        .and_then(Step::from_statement)
        .is_some_and(|previous| follows(&previous, &first))
    {
        return;
    }
    let mut steps = vec![first];
    for step in suite.next_siblings().iter().map_while(Step::from_statement) {
        if !steps.last().is_some_and(|last| follows(last, &step)) {
            break;
        }
        steps.push(step);
    }
    let [first, second, third, ..] = steps.as_slice() else {
        return;
    };
    if steps.iter().all(Step::replaces_text) {
        return;
    }

    let frame = first.frame;
    let message = format!(
        "{frame} is assigned three or more times in a row, each time from a method of itself, so \
         every line leaves a half-built frame under the final name. Write one chain, as in {frame} \
         = {frame}.{}(...).{}(...).{}(...), in parentheses with one method per line.",
        first.method, second.method, third.method
    );
    let fix = one_chain(checker, &steps);
    checker.report_full(&RULE, RULE.severity, statement.range(), message, fix);
}

/// `frame = frame.method(...)`.
struct Step<'a> {
    statement: &'a Stmt,
    frame: &'a str,
    method: &'a str,
    call: &'a ExprCall,
}

impl<'a> Step<'a> {
    fn from_statement(statement: &'a Stmt) -> Option<Self> {
        let Stmt::Assign(assign) = statement else {
            return None;
        };
        let ([Expr::Name(target)], Expr::Call(call)) =
            (assign.targets.as_slice(), assign.value.as_ref())
        else {
            return None;
        };
        let attr = call.func.as_attribute_expr()?;
        let (frame, method) = (target.id.as_str(), attr.attr.as_str());
        (is_name(&attr.value, frame) && returns_frame(method)).then_some(Self {
            statement,
            frame,
            method,
            call,
        })
    }

    /// Returns `true` for `text.replace("a", "b")`. A run of only these more often holds a `str`.
    fn replaces_text(&self) -> bool {
        self.method == "replace"
            && matches!(
                self.call.arguments.args.as_ref(),
                [
                    Expr::StringLiteral(_) | Expr::FString(_),
                    Expr::StringLiteral(_) | Expr::FString(_),
                    ..
                ]
            )
            && self.call.arguments.keywords.is_empty()
    }
}

/// Methods that return a frame or a Series. The methods of `str` are left out.
fn returns_frame(method: &str) -> bool {
    matches!(
        method,
        "assign"
            | "rename"
            | "rename_axis"
            | "drop"
            | "dropna"
            | "fillna"
            | "ffill"
            | "bfill"
            | "interpolate"
            | "query"
            | "merge"
            | "join"
            | "sort_values"
            | "sort_index"
            | "reset_index"
            | "set_index"
            | "set_axis"
            | "astype"
            | "convert_dtypes"
            | "drop_duplicates"
            | "pipe"
            | "melt"
            | "pivot"
            | "pivot_table"
            | "stack"
            | "unstack"
            | "explode"
            | "filter"
            | "reindex"
            | "replace"
            | "round"
            | "clip"
            | "where"
            | "mask"
            | "head"
            | "tail"
            | "sample"
            | "nlargest"
            | "nsmallest"
            | "add_prefix"
            | "add_suffix"
            | "droplevel"
            | "swaplevel"
            | "reorder_levels"
            | "tz_localize"
            | "tz_convert"
            | "asfreq"
            | "shift"
            | "diff"
            | "transform"
            | "apply"
            | "map"
            | "eval"
            | "truncate"
            | "to_frame"
            | "squeeze"
    )
}

/// Returns `true` for a comment that starts a cell: `# %%`, `# <codecell>` or `# In[1]:`.
pub(super) fn has_cell_marker(checker: &Checker<'_>, range: TextRange) -> bool {
    checker
        .tokens()
        .in_range(range)
        .iter()
        .filter(|token| token.kind() == TokenKind::Comment)
        .any(|token| {
            let text = checker.slice(token.range());
            let text = text.strip_prefix('#').unwrap_or(text).trim_start();
            text.starts_with("%%")
                || text.starts_with("<codecell>")
                || text
                    .strip_prefix("In[")
                    .and_then(|rest| rest.split_once(']'))
                    .is_some_and(|(number, _)| {
                        number
                            .chars()
                            .all(|character| character == ' ' || character.is_ascii_digit())
                    })
        })
}

/// Put the first value in parentheses and move the method of every later step below it.
///
/// Comments may stay where they are, because the parentheses hold them too.
fn one_chain(checker: &Checker<'_>, steps: &[Step<'_>]) -> Option<Fix> {
    let source = checker.source();
    let newline = checker.stylist().line_ending().as_str();
    let unit = checker.stylist().indentation().as_str();
    let (first, later) = steps.split_first()?;
    let indentation = indentation_at_offset(first.statement.start(), source)?;
    let mut edits = Vec::new();
    let mut end = first.statement.end();
    for step in later {
        let attr = step.call.func.as_attribute_expr()?;
        // This step reads the frame that the step before it made.
        let reads_frame = step
            .call
            .arguments
            .iter_source_order()
            .any(|argument| mentions_name(argument.value(), step.frame));
        if reads_frame {
            return None;
        }
        let between = TextRange::new(end, step.statement.start());
        for token in checker.tokens().in_range(between) {
            if token.kind() == TokenKind::Comment
                && indentation_at_offset(token.start(), source).is_some()
            {
                edits.push(Edit::insertion(unit.to_string(), token.start()));
            }
        }
        let receiver = TextRange::new(step.statement.start(), value_range(checker, attr).end());
        if has_comment(checker, receiver) {
            return None;
        }
        edits.push(Edit::range_replacement(unit.to_string(), receiver));
        end = step.statement.end();
    }
    for (idx, step) in steps.iter().enumerate() {
        // Without this the value or the method is in parentheses of its own.
        if step.call.end() != step.statement.end()
            || method_suffix_range(checker, step.call).is_none()
            || checker
                .indexer()
                .in_multi_statement_line(step.statement, source)
        {
            return None;
        }
        let scan_range = if idx == 0 {
            step.call.range()
        } else {
            let attr = step.call.func.as_attribute_expr()?;
            TextRange::new(value_range(checker, attr).end(), step.call.end())
        };
        for token in checker.tokens().in_range(scan_range) {
            let is_blank = source[usize::from(token.end())..].starts_with(['\n', '\r']);
            if token.kind() == TokenKind::NonLogicalNewline && !is_blank {
                edits.push(Edit::insertion(unit.to_string(), token.end()));
            }
        }
    }
    edits.push(Edit::insertion(format!("{newline}{indentation})"), end));
    Some(Fix::unsafe_edits(
        Edit::insertion(format!("({newline}{indentation}{unit}"), first.call.start()),
        edits,
    ))
}
