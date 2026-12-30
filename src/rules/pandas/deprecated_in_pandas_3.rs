use ruff_diagnostics::{Edit, Fix, IsolationLevel};
use ruff_python_ast::helpers::side_effect;
use ruff_python_ast::name::QualifiedName;
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ExprStringLiteral, Stmt};
use ruff_python_semantic::Imported;
use ruff_python_trivia::indentation_at_offset;
use ruff_source_file::LineRanges;
use ruff_text_size::{Ranged, TextRange, TextSize};

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{
    current_suite, has_comment, has_name_word, is_numpy_value, is_pandas_function, qualified_in,
    range_in_parent,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/deprecated-in-pandas-3",
    name: "deprecated-in-pandas-3",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Replace names and arguments that warn on pandas 3.",
};

/// Check a call. `check_option` checks option setters, which are whole statements.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let member = qualified_in(checker, &call.func, "pandas");
    let member = member.as_ref().map(QualifiedName::segments);
    if let (Some(["pandas", "Timestamp", constructor]), Expr::Attribute(attr)) =
        (member, call.func.as_ref())
    {
        utc_timestamp(checker, call, attr, constructor);
        return;
    }
    let method = match call.func.as_ref() {
        Expr::Attribute(attr) => attr.attr.as_str(),
        _ => "",
    };
    match (member, method) {
        (Some(["pandas", "Timedelta" | "to_timedelta"]), _) => timedelta_units(checker, call),
        (Some(["pandas", "Grouper"]), _) | (_, "resample") => {
            if let Some(offset) = call.arguments.find_keyword("offset") {
                timedelta_text(checker, &offset.value);
            }
        }
        (Some(["pandas", "concat" | "merge"]), _) => {
            copy_keyword(checker, call, true);
        }
        (_, "astype") => {
            if is_frame_or_column(call) {
                copy_keyword(checker, call, false);
            }
        }
        (
            _,
            "rename" | "rename_axis" | "merge" | "reindex" | "reindex_like" | "set_axis"
            | "infer_objects" | "align" | "tz_localize" | "tz_convert" | "transpose"
            | "to_timestamp" | "to_period",
        ) => {
            if let Expr::Attribute(attr) = call.func.as_ref()
                && !is_foreign_receiver(checker, &attr.value)
            {
                let safe = super::is_proven_pandas_receiver(checker, &attr.value);
                copy_keyword(checker, call, safe);
            }
        }
        _ => {}
    }
}

/// `pd.Timestamp.utcnow()` and `pd.Timestamp.utcfromtimestamp(t)`.
fn utc_timestamp<'a>(
    checker: &mut Checker<'a>,
    call: &'a ExprCall,
    attr: &'a ExprAttribute,
    constructor: &str,
) {
    let arguments = &call.arguments;
    let timestamp = checker.slice(attr.value.as_ref());
    let (replacement, edits) = match (constructor, arguments.len()) {
        ("utcnow", 0) => {
            let argument = Edit::range_replacement("(\"UTC\")".to_string(), arguments.range());
            ("now(\"UTC\")".to_string(), Some(("now", argument)))
        }
        ("utcfromtimestamp", 1) => {
            // A keyword or `*args` leaves no place for the second positional argument.
            let argument = arguments
                .find_positional(0)
                .filter(|time| !time.is_generator_expr())
                .map(|time| {
                    let time = range_in_parent(checker, time, arguments.into());
                    Edit::insertion(", \"UTC\"".to_string(), time.end())
                });
            (
                format!(
                    "fromtimestamp({}, \"UTC\")",
                    checker.slice(arguments.inner_range())
                ),
                argument.map(|argument| ("fromtimestamp", argument)),
            )
        }
        _ => return,
    };
    let message = format!(
        "Timestamp.{constructor} is deprecated. Write {timestamp}.{replacement}, which returns the \
         same time."
    );
    let fix = edits
        .filter(|_| !has_comment(checker, arguments.range()))
        .map(|(name, argument)| {
            Fix::safe_edits(
                Edit::range_replacement(name.to_string(), attr.attr.range()),
                [argument],
            )
        });
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

/// `pd.Timedelta("1H")`, `pd.Timedelta(1, "H")` and `pd.to_timedelta(x, unit="H")`.
fn timedelta_units<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if let Some(value) = call.arguments.find_positional(0) {
        timedelta_text(checker, value);
    }
    if let Some(Expr::StringLiteral(unit)) = call.arguments.find_argument_value("unit", 1)
        && matches!(unit.value.to_str(), "H" | "S")
    {
        old_unit(checker, unit, "The unit", " is deprecated");
    }
}

/// `"1H"` or `" 30S"`, one number with an old unit.
fn timedelta_text<'a>(checker: &mut Checker<'a>, value: &'a Expr) {
    let Expr::StringLiteral(text) = value else {
        return;
    };
    let is_old = text
        .value
        .to_str()
        .strip_suffix(['H', 'S'])
        .map(str::trim)
        .is_some_and(|count| !count.is_empty() && count.bytes().all(|byte| byte.is_ascii_digit()));
    if is_old {
        old_unit(
            checker,
            text,
            "The unit in",
            " is deprecated in Timedelta text",
        );
    }
}

/// Report a text that ends in `H` or `S`, and write that letter in lower case.
fn old_unit(checker: &mut Checker<'_>, text: &ExprStringLiteral, subject: &str, problem: &str) {
    let Some(literal) = text.as_single_part_string() else {
        return;
    };
    let end = literal.content_range().end();
    let letter = TextRange::new(end - TextSize::from(1), end);
    let unit = match checker.slice(letter) {
        "H" => "h",
        "S" => "s",
        _ => return,
    };
    let message = format!(
        "{subject} {}{problem}. Write {}{unit}{}.",
        checker.slice(text),
        checker.slice(TextRange::new(text.start(), letter.start())),
        checker.slice(TextRange::new(end, text.end()))
    );
    let fix = Fix::safe_edit(Edit::range_replacement(unit.to_string(), letter));
    checker.report_with_fix(&RULE, text.range(), message, fix);
}

/// Drop `copy=` from a call.
fn copy_keyword(checker: &mut Checker<'_>, call: &ExprCall, allow_safe: bool) {
    let Some(copy) = call.arguments.find_keyword("copy") else {
        return;
    };
    let fix = side_effect(&copy.value, |id| checker.semantic().has_builtin_binding(id))
        .is_absent()
        .then(|| remove_keyword_argument(&call.arguments, copy, checker.tokens(), checker.source()))
        .flatten()
        .map(|edit| {
            if allow_safe && copy.value.is_literal_expr() {
                Fix::safe_edit(edit)
            } else {
                Fix::unsafe_edit(edit)
            }
        });
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "The copy keyword is deprecated, because copy-on-write decides when pandas copies data. \
         Drop copy=.",
        fix,
    );
}

fn is_foreign_receiver<'a>(checker: &Checker<'a>, receiver: &'a Expr) -> bool {
    if is_numpy_value(checker, receiver) {
        return true;
    }
    if let Some(qname) = checker.semantic().resolve_qualified_name(receiver)
        && qname.segments().first() != Some(&"pandas")
    {
        return true;
    }
    if let Expr::Name(name) = receiver
        && let Some(bid) = checker.semantic().resolve_name(name)
        && checker
            .semantic()
            .binding(bid)
            .as_any_import()
            .is_some_and(|imp| imp.qualified_name().segments().first() != Some(&"pandas"))
    {
        return true;
    }
    false
}

/// Returns `true` if `call` is a method of a column such as `df["a"]` or of a value named like a
/// frame. The `astype` of `NumPy` has a `copy` keyword that stays.
fn is_frame_or_column(call: &ExprCall) -> bool {
    let Expr::Attribute(attr) = call.func.as_ref() else {
        return false;
    };
    let is_label = |expr: &Expr| {
        matches!(
            expr,
            Expr::StringLiteral(_) | Expr::FString(_) | Expr::Name(_)
        )
    };
    match attr.value.as_ref() {
        Expr::Subscript(subscript) => {
            !subscript.value.is_attribute_expr()
                && match subscript.slice.as_ref() {
                    Expr::Tuple(tuple) if !tuple.parenthesized => tuple.iter().any(is_label),
                    label => is_label(label),
                }
        }
        value => has_name_word(value, &["df", "frame"]),
    }
}

/// Check a statement that sets a deprecated option.
pub fn check_option<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    if is_option(checker, stmt, "chained_assignment") {
        checker.report(
            &RULE,
            stmt.range(),
            "mode.chained_assignment has no effect in pandas 3. To suppress or escalate the warning, use warnings.filterwarnings with category=pandas.errors.ChainedAssignmentError.",
        );
        return;
    }
    if !is_option(checker, stmt, "copy_on_write") {
        return;
    }
    let fix = delete_option(checker, stmt).map(|(edit, is_deletion)| {
        let fix = Fix::unsafe_edit(edit);
        match (is_deletion, checker.semantic().current_statement_parent()) {
            (true, Some(parent)) => fix.isolate(IsolationLevel::Group(u32::from(parent.start()))),
            _ => fix,
        }
    });
    checker.report_full(
        &RULE,
        RULE.severity,
        stmt.range(),
        "Copy-on-write is always on in pandas 3, and this option is deprecated. Delete the line.",
        fix,
    );
}

/// Match a standalone setter for a specific `mode` option.
fn is_option(checker: &Checker<'_>, stmt: &Stmt, option_name: &str) -> bool {
    match stmt {
        Stmt::Expr(statement) => {
            let Expr::Call(call) = statement.value.as_ref() else {
                return false;
            };
            matches!(
                (call.arguments.args.as_ref(), call.arguments.keywords.as_ref()),
                ([Expr::StringLiteral(name), value], [])
                    if name.value.to_str().strip_prefix("mode.") == Some(option_name)
                        && (option_name != "chained_assignment" || !matches!(value, Expr::Starred(_)))
            ) && is_pandas_function(checker, &call.func, "set_option")
        }
        Stmt::Assign(assign) => {
            let [target @ Expr::Attribute(option)] = assign.targets.as_slice() else {
                return false;
            };
            option.attr.as_str() == option_name
                && checker.resolves_unambiguously_to_module(target, "pandas")
                && checker
                    .semantic()
                    .matches_qualified_name(target, &["pandas", "options", "mode", option_name])
        }
        _ => false,
    }
}

/// Delete the option, or write `pass` where a block would have no statement left.
fn delete_option<'a>(checker: &Checker<'a>, stmt: &'a Stmt) -> Option<(Edit, bool)> {
    let semantic = checker.semantic();
    if has_comment(checker, stmt.range()) {
        return None;
    }
    let is_nested = semantic.current_statement_parent().is_some();
    let suite = current_suite(checker)?;
    // One pass can delete every option of a block.
    let empties_block = is_nested
        && suite
            .iter()
            .all(|sibling| is_option(checker, sibling, "copy_on_write"));
    let shares_line = indentation_at_offset(stmt.start(), checker.source()).is_none()
        || checker
            .indexer()
            .in_multi_statement_line(stmt, checker.source());
    if empties_block || shares_line {
        return Some((
            Edit::range_replacement("pass".to_string(), stmt.range()),
            false,
        ));
    }
    let line = checker.source().full_lines_range(stmt.range());
    // A comment after the statement stays on its line.
    let deleted = if has_comment(checker, line) {
        stmt.range()
    } else {
        line
    };
    Some((Edit::range_deletion(deleted), true))
}
