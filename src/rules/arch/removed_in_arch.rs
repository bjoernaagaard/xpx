use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::traversal::{EnclosingSuite, suite};
use ruff_python_ast::{
    Alias, ExceptHandler, Expr, ExprAttribute, ExprCall, Keyword, Stmt, StmtIf, StmtImportFrom,
    StmtTry,
};
use ruff_python_edits::unwrapped_call_argument;
use ruff_source_file::LineRanges;
use ruff_text_size::{Ranged, TextSize};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::{
    BLOCK_BOOTSTRAPS, BOOTSTRAPS, COMPARISONS, Callee, DISTRIBUTIONS, callee, expected_to_raise,
    has_keyword_unpacking, is_arch_result, is_instance_of, keyword_value, last_identifier,
    own_line_indentation,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "arch/removed-in-arch",
    name: "removed-in-arch",
    pack: Pack::Arch,
    severity: Severity::Error,
    fix_safety: FixSafety::Mixed,
    summary: "Replace forms that arch 8.0 and 9.0 removed.",
};

const FUTURE_MESSAGE: &str = "arch 9.0 removed arch.__future__, and this import raises ModuleNotFoundError. It has done nothing since arch 6.2, where forecast got reindex=False as its default. Delete the import.";
const COV_NW_MESSAGE: &str = "arch.utility has not exported cov_nw since arch 8.0, and this import raises ImportError. Import it from arch.utility.cov.";
const PLOT_TYPE_MESSAGE: &str = "arch 9.0 removed the type keyword of hedgehog_plot, and this call raises TypeError. Write plot_type, which takes the same values.";

/// Check the removed imports and the assignments to attributes that are read only now.
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if !matches!(
        stmt,
        Stmt::Import(_) | Stmt::ImportFrom(_) | Stmt::Assign(_) | Stmt::AnnAssign(_)
    ) || !checker.is_rule_enabled(&RULE)
    {
        return;
    }
    match stmt {
        Stmt::Import(import) if import.names.iter().any(is_future_alias) => {
            report_future_import(checker, stmt);
        }
        Stmt::ImportFrom(import) if import.level == 0 => match import.module.as_deref() {
            Some(module) if is_future_module(module) => report_future_import(checker, stmt),
            Some("arch.utility") => check_utility_import(checker, stmt, import),
            _ => {}
        },
        Stmt::Assign(assign) => {
            for target in &assign.targets {
                if check_read_only(checker, stmt, target) {
                    break;
                }
            }
        }
        Stmt::AnnAssign(assign) if assign.value.is_some() => {
            check_read_only(checker, stmt, &assign.target);
        }
        _ => {}
    }
}

/// Check the removed keywords, methods and properties.
pub fn check<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
    match expr {
        Expr::Call(call) if checker.is_rule_enabled(&RULE) => match callee(checker, call) {
            Some(Callee::Arch(name)) => check_constructor(checker, call, name),
            Some(Callee::Method { name, receiver }) => check_method(checker, call, name, receiver),
            None => {}
        },
        Expr::Attribute(attribute)
            if attribute.attr.as_str() == "random_state" && checker.is_rule_enabled(&RULE) =>
        {
            check_random_state_property(checker, attribute);
        }
        _ => {}
    }
}

fn is_future_module(module: &str) -> bool {
    module == "arch.__future__" || module.starts_with("arch.__future__.")
}

fn is_future_alias(alias: &Alias) -> bool {
    is_future_module(alias.name.as_str())
}

/// Returns `true` if deleting `stmt` deletes imports from `arch.__future__` only.
fn is_future_import(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Import(import) => import.names.iter().all(is_future_alias),
        Stmt::ImportFrom(import) => {
            import.level == 0 && import.module.as_deref().is_some_and(is_future_module)
        }
        _ => false,
    }
}

fn report_future_import<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if is_compat_code(checker) {
        return;
    }
    let fix = is_future_import(stmt).then(|| Fix::unsafe_edit(delete_import(checker, stmt)));
    checker.report_full(
        RULE.since("9.0"),
        RULE.severity,
        stmt.range(),
        FUTURE_MESSAGE,
        fix,
    );
}

fn delete_import<'a>(checker: &Checker<'a>, stmt: &'a Stmt) -> Edit {
    let siblings = match checker.semantic().current_statement_parent() {
        Some(parent) => suite(stmt, parent),
        None => EnclosingSuite::new(checker.module_body(), stmt.into()),
    };
    // One pass can delete every import from `arch.__future__`, and a block needs a statement.
    let empties_block = siblings.is_none_or(|block| block.iter().all(is_future_import));
    if empties_block
        || own_line_indentation(checker, stmt).is_none()
        || checker
            .indexer()
            .in_multi_statement_line(stmt, checker.source())
    {
        return Edit::range_replacement("pass".to_string(), stmt.range());
    }
    Edit::range_deletion(checker.source().full_lines_range(stmt.range()))
}

/// Check `from arch.utility import cov_nw`.
///
/// The spec also has a fallback for a statement that contains the text `cov_nw` without importing
/// that name, such as `import test as cov_nw`. Such an import runs, so it is not reported.
fn check_utility_import(checker: &mut Checker<'_>, stmt: &Stmt, import: &StmtImportFrom) {
    let (moved, kept): (Vec<&Alias>, Vec<&Alias>) = import
        .names
        .iter()
        .partition(|alias| alias.name.as_str() == "cov_nw");
    if moved.is_empty() || is_compat_code(checker) {
        return;
    }
    let edit = if kept.is_empty() {
        import
            .module
            .as_ref()
            .map(|module| Edit::range_replacement("arch.utility.cov".to_string(), module.range()))
    } else if checker
        .tokens()
        .in_range(stmt.range())
        .iter()
        .any(|token| token.kind() == TokenKind::Comment)
        || has_overlapping_bound_names(&kept, &moved)
    {
        None
    } else {
        let separator = own_line_indentation(checker, stmt).map_or_else(
            || "; ".to_string(),
            |indentation| {
                let newline = checker.stylist().line_ending().as_str();
                format!("{newline}{indentation}")
            },
        );
        Some(Edit::range_replacement(
            format!(
                "from arch.utility import {}{separator}from arch.utility.cov import {}",
                join_aliases(&kept),
                join_aliases(&moved),
            ),
            stmt.range(),
        ))
    };
    checker.report_full(
        &RULE,
        RULE.severity,
        stmt.range(),
        COV_NW_MESSAGE,
        edit.map(Fix::safe_edit),
    );
}

fn bound_alias_name(alias: &Alias) -> &str {
    alias
        .asname
        .as_ref()
        .map_or(alias.name.as_str(), |asname| asname.as_str())
}

fn has_overlapping_bound_names(kept: &[&Alias], moved: &[&Alias]) -> bool {
    kept.iter().any(|k| {
        let k_name = bound_alias_name(k);
        moved.iter().any(|m| bound_alias_name(m) == k_name)
    })
}

fn join_aliases(aliases: &[&Alias]) -> String {
    let names: Vec<String> = aliases
        .iter()
        .map(|alias| match &alias.asname {
            Some(asname) => format!("{} as {}", alias.name, asname),
            None => alias.name.to_string(),
        })
        .collect();
    names.join(", ")
}

fn check_read_only<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt, target: &'a Expr) -> bool {
    let Expr::Attribute(attribute) = target else {
        return false;
    };
    let classes = match attribute.attr.as_str() {
        "block_size" => BLOCK_BOOTSTRAPS,
        "bootstrap" => COMPARISONS,
        _ => return false,
    };
    if !is_bound_instance(checker, &attribute.value, classes) || is_compat_code(checker) {
        return false;
    }
    let message = format!(
        "{} of this object is read only since arch 9.0, and the assignment raises AttributeError. Create a new object with the value you want.",
        attribute.attr,
    );
    checker.report(RULE.since("9.0"), stmt.range(), message);
    true
}

/// Returns `true` for a variable that the file assigns from `classes` and nothing else.
fn is_bound_instance<'a>(checker: &Checker<'a>, expr: &'a Expr, classes: &[&str]) -> bool {
    expr.is_name_expr() && is_instance_of(checker, expr, classes)
}

fn check_constructor(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    if BOOTSTRAPS.contains(&name) {
        check_random_state_keyword(
            checker,
            call,
            "which now reads it as data and raises",
            false,
        );
    } else if DISTRIBUTIONS.contains(&name) {
        check_random_state_keyword(checker, call, "and this call raises", true);
        check_distribution_positional(checker, call);
    } else if matches!(name, "SPA" | "StepM" | "RealityCheck") {
        check_nested_pair(checker, call);
    }
}

/// `seed` came in arch 5.0, so the fix breaks 4.19 unless `arch >= 5.0` is declared.
fn check_random_state_keyword(
    checker: &mut Checker<'_>,
    call: &ExprCall,
    effect: &str,
    reject_positional: bool,
) {
    let Some(keyword) = call.arguments.find_keyword("random_state") else {
        return;
    };
    if is_compat_code(checker) {
        return;
    }
    let message = format!(
        "arch 8.0 removed the random_state keyword of {}, {effect} TypeError. Write seed, which takes the same RandomState, a Generator or an integer.",
        checker.slice(&*call.func),
    );
    let collision_risk = has_keyword_unpacking(&call.arguments)
        || (reject_positional && !call.arguments.args.is_empty());
    let fix = rename_keyword(call, keyword, "seed").map(|edit| {
        if collision_risk {
            Fix::unsafe_edit(edit)
        } else {
            Fix::safe_edit(edit)
        }
    });
    report_keyword_name(
        checker,
        RULE.since("8.0").replacement(&[5, 0]),
        keyword,
        message,
        fix,
    );
}

fn rename_keyword(call: &ExprCall, keyword: &Keyword, name: &str) -> Option<Edit> {
    if call.arguments.find_keyword(name).is_some() {
        return None;
    }
    let old = keyword.arg.as_ref()?;
    Some(Edit::range_replacement(name.to_string(), old.range()))
}

fn report_keyword_name(
    checker: &mut Checker<'_>,
    variant: crate::upgrade::Variant,
    keyword: &Keyword,
    message: impl Into<String>,
    fix: Option<Fix>,
) {
    let range = keyword.arg.as_ref().map_or(keyword.range(), Ranged::range);
    checker.report_full(variant, RULE.severity, range, message, fix);
}

fn check_distribution_positional(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(first) = call.arguments.args.first() else {
        return;
    };
    if first.is_starred_expr() || is_compat_code(checker) {
        return;
    }
    let class = checker.slice(&*call.func);
    let prefix = format!(
        "{class} takes no positional argument since arch 8.0, and this call raises TypeError."
    );
    if call.arguments.len() > 1 {
        let message = format!("{prefix} Pass the RandomState, a Generator or an integer as seed.");
        checker.report(&RULE, call.range(), message);
        return;
    }
    let message = format!(
        "{prefix} Write {class}(seed={}), which takes the same RandomState, a Generator or an integer.",
        checker.slice(first),
    );
    // An argument in parentheses keeps them: `Normal((rs))` becomes `Normal(seed=(rs))`.
    let after_paren = call.arguments.start() + TextSize::from(1);
    let fix = (!first.is_generator_expr() && !first.is_named_expr())
        .then(|| Fix::safe_edit(Edit::insertion("seed=".to_string(), after_paren)));
    checker.report_full(
        RULE.since("8.0").replacement(&[5, 0]),
        RULE.severity,
        call.range(),
        message,
        fix,
    );
}

fn check_nested_pair(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(nested) = call.arguments.find_keyword("nested") else {
        return;
    };
    let is_bool = |value: &Expr, expected: bool| matches!(value, Expr::BooleanLiteral(literal) if literal.value == expected);
    if !is_bool(&nested.value, true)
        || !keyword_value(call, "studentize").is_some_and(|value| is_bool(value, false))
        || is_compat_code(checker)
    {
        return;
    }
    let message = format!(
        "{} takes nested=True only with studentize=True since arch 9.0, and this call raises ValueError. Drop nested, or drop studentize=False.",
        checker.slice(&*call.func),
    );
    checker.report(RULE.since("9.0"), nested.range(), message);
}

fn check_method<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, name: &str, receiver: &'a Expr) {
    match name {
        "hedgehog_plot" => {
            let Some(keyword) = call.arguments.find_keyword("type") else {
                return;
            };
            if is_compat_code(checker) {
                return;
            }
            // `plot_type` was added in arch 4.12; promote only on proven arch results when
            // `arch >= 4.12` is declared.
            let can_rename = !has_keyword_unpacking(&call.arguments)
                && !call.arguments.args.iter().any(Expr::is_starred_expr)
                && call.arguments.args.len() < 7;
            let proven_receiver = is_arch_result(checker, receiver);
            let fix = can_rename
                .then(|| rename_keyword(call, keyword, "plot_type"))
                .flatten()
                .map(|edit| {
                    if proven_receiver {
                        Fix::safe_edit(edit)
                    } else {
                        Fix::unsafe_edit(edit)
                    }
                });
            report_keyword_name(
                checker,
                RULE.since("9.0").replacement(&[4, 12]),
                keyword,
                PLOT_TYPE_MESSAGE,
                fix,
            );
        }
        "seed" | "get_state" | "set_state" => {
            let is_bootstrap = is_bound_instance(checker, receiver, BOOTSTRAPS);
            if (!is_bootstrap && !is_bound_instance(checker, receiver, RESAMPLERS))
                || is_compat_code(checker)
            {
                return;
            }
            let state = is_bootstrap
                .then(|| state_property(checker, call, name, receiver))
                .flatten();
            let (message, fix) = state.map_or_else(
                || {
                    let message = format!(
                        "arch 8.0 removed {name} from the bootstraps and the multiple comparison tests, and this call raises AttributeError. Pass seed when the object is created, and read or set the generator's state through the state property."
                    );
                    (message, None)
                },
                |(message, edit)| {
                    let fix = if checker.indexer().comment_ranges().intersects(edit.range()) {
                        Fix::unsafe_edit(edit)
                    } else {
                        Fix::safe_edit(edit)
                    };
                    (message, Some(fix))
                },
            );
            checker.report_full(
                RULE.since("8.0").replacement(&[5, 0]),
                RULE.severity,
                call.range(),
                message,
                fix,
            );
        }
        _ => {}
    }
}

/// Every class that lost `seed`, `get_state` and `set_state`.
const RESAMPLERS: &[&str] = &[
    "IIDBootstrap",
    "IndependentSamplesBootstrap",
    "StationaryBootstrap",
    "CircularBlockBootstrap",
    "MovingBlockBootstrap",
    "LocalBlockBootstrap",
    "SPA",
    "StepM",
    "MCS",
    "RealityCheck",
];

/// The message and edit for `bs.get_state()` and the statement `bs.set_state(state)`.
///
/// The `state` property came in arch 5.0, so the fix breaks 4.19 unless `arch >= 5.0` is declared.
fn state_property(
    checker: &Checker<'_>,
    call: &ExprCall,
    method: &str,
    receiver: &Expr,
) -> Option<(String, Edit)> {
    let object = checker.slice(receiver);
    if method == "get_state" && call.arguments.is_empty() {
        let message = format!(
            "arch 8.0 removed get_state from the bootstraps, and this call raises AttributeError. Write {object}.state, which holds the state of the bootstrap's generator."
        );
        let tail = &checker.source()[call.end().to_usize()..];
        let pad = if tail.starts_with(|c: char| c.is_alphanumeric() || c == '_') {
            " "
        } else {
            ""
        };
        let edit = Edit::range_replacement(format!("{object}.state{pad}"), call.range());
        return Some((message, edit));
    }
    let [state] = &*call.arguments.args else {
        return None;
    };
    let semantic = checker.semantic();
    let statement = semantic.current_statement();
    if method != "set_state"
        || state.is_starred_expr()
        || !call.arguments.keywords.is_empty()
        || !statement.is_expr_stmt()
        || semantic.current_expression_parent().is_some()
    {
        return None;
    }
    let message = format!(
        "arch 8.0 removed set_state from the bootstraps, and this call raises AttributeError. Write {object}.state = {}.",
        checker.slice(state),
    );
    let value = unwrapped_call_argument(
        call,
        state,
        Some(statement.into()),
        checker.tokens(),
        checker.source(),
    );
    let edit = Edit::range_replacement(format!("{object}.state = {value}"), statement.range());
    Some((message, edit))
}

/// The `generator` property came in arch 5.0, so the fix breaks 4.19 unless `arch >= 5.0` is
/// declared.
fn check_random_state_property<'a>(checker: &mut Checker<'a>, attribute: &'a ExprAttribute) {
    let is_called = matches!(checker.semantic().current_expression_parent(), Some(Expr::Call(call))
        if matches!(call.func.as_ref(), Expr::Attribute(func) if std::ptr::eq(func, attribute)));
    if is_called
        || !is_bound_instance(checker, &attribute.value, BOOTSTRAPS)
        || is_compat_code(checker)
    {
        return;
    }
    let message = format!(
        "arch 8.0 removed the random_state property of the bootstraps, and using it raises AttributeError. Write {}.generator, the RandomState or Generator that the bootstrap draws from.",
        checker.slice(&*attribute.value),
    );
    let edit = Edit::range_replacement("generator".to_string(), attribute.attr.range());
    let fix = if attribute.ctx.is_load() {
        Fix::safe_edit(edit)
    } else {
        Fix::unsafe_edit(edit)
    };
    checker.report_with_fix(
        RULE.since("8.0").replacement(&[5, 0]),
        attribute.range(),
        message,
        fix,
    );
}

/// Returns `true` inside a `try` that catches the error of a removed form, behind a version check,
/// and in a block that expects an error or a warning.
fn is_compat_code(checker: &Checker<'_>) -> bool {
    expected_to_raise(checker)
        || checker
            .semantic()
            .current_statements()
            .any(|stmt| match stmt {
                Stmt::Try(try_stmt) => catches_removal(try_stmt),
                Stmt::If(if_stmt) => checks_version(if_stmt),
                _ => false,
            })
}

fn catches_removal(try_stmt: &StmtTry) -> bool {
    const ERRORS: &[&str] = &[
        "ImportError",
        "ModuleNotFoundError",
        "AttributeError",
        "TypeError",
        "ValueError",
        "Exception",
    ];
    try_stmt.handlers.iter().any(|handler| {
        let ExceptHandler::ExceptHandler(handler) = handler;
        handler.type_.as_deref().is_none_or(|caught| {
            any_over_expr(caught, |expr| {
                last_identifier(expr)
                    .is_some_and(|name| ERRORS.iter().any(|error| name.contains(error)))
            })
        })
    })
}

fn checks_version(if_stmt: &StmtIf) -> bool {
    let is_version_test = |test: &Expr| {
        any_over_expr(test, |expr| {
            last_identifier(expr).is_some_and(|name| {
                name.contains("__version__")
                    || name.contains("parse_version")
                    || name.contains("arch_version")
                    || name.contains("ARCH_V")
            })
        })
    };
    is_version_test(&if_stmt.test)
        || if_stmt
            .elif_else_clauses
            .iter()
            .filter_map(|clause| clause.test.as_ref())
            .any(is_version_test)
}
