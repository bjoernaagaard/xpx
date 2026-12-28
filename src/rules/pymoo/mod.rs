mod algorithm_read_after_minimize;
mod constraint_not_declared;
mod decision_weights;
mod removed_in_pymoo;
mod removed_modules;
mod removed_names;

use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::name::QualifiedName;
use ruff_python_ast::{
    Arguments, ExceptHandler, Expr, ExprAttribute, ExprCall, ModModule, Stmt, StmtClassDef,
};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

pub const RULES: &[&RuleMeta] = &[
    &algorithm_read_after_minimize::RULE,
    &constraint_not_declared::RULE,
    &decision_weights::RULE,
    &removed_in_pymoo::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[(
    "pymoo/constraint-not-declared",
    "Both variants have only a legacy fix plan, which asks for the number of constraints. A guessed \
     count can still raise.",
)];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if checker.is_rule_enabled(&removed_in_pymoo::RULE) {
        removed_in_pymoo::check_import(checker, stmt);
    }
    if let Stmt::Assign(assign) = stmt
        && checker.is_rule_enabled(&constraint_not_declared::RULE)
    {
        constraint_not_declared::check(checker, assign);
    }
}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

#[inline]
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if checker.is_rule_enabled(&removed_in_pymoo::RULE) {
        removed_in_pymoo::check(checker, call);
    }
    if checker.is_rule_enabled(&decision_weights::RULE) {
        decision_weights::check_asf(checker, call);
    }
    check_pymoo_call(checker, call);
}

/// Check a call of a class or function that pymoo defines.
fn check_pymoo_call(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(path) = pymoo_path(checker, &call.func) else {
        return;
    };
    match path.segments() {
        ["pymoo", "mcdm", "pseudo_weights", "PseudoWeights"]
            if checker.is_rule_enabled(&decision_weights::RULE) =>
        {
            decision_weights::check_pseudo_weights(checker, call);
        }
        _ => {}
    }
}

#[inline]
pub fn check_attribute<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
    if checker.is_rule_enabled(&algorithm_read_after_minimize::RULE) {
        algorithm_read_after_minimize::check(checker, attr);
    }
}

/// Resolve `expr` to its dotted path if its first name can only come from a `pymoo` import.
fn pymoo_path<'a: 'e, 'e>(checker: &Checker<'a>, expr: &'e Expr) -> Option<QualifiedName<'e>> {
    checker
        .semantic()
        .resolve_qualified_name(expr)
        .filter(|path| {
            path.segments().first() == Some(&"pymoo")
                && checker.resolves_unambiguously_to_module(expr, "pymoo")
        })
}

fn is_minimize_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    pymoo_path(checker, &call.func)
        .is_some_and(|path| path.segments() == ["pymoo", "optimize", "minimize"])
}

fn has_unpacked_keywords(arguments: &Arguments) -> bool {
    arguments.keywords.iter().any(|kw| kw.arg.is_none())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProblemBase {
    /// `Problem` evaluates the whole population in one call.
    Problem,
    /// `ElementwiseProblem` evaluates one solution at a time.
    Elementwise,
}

fn problem_base(checker: &Checker<'_>, expr: &Expr) -> Option<ProblemBase> {
    match pymoo_path(checker, expr)?.segments() {
        ["pymoo", "core", "problem", "Problem"] => Some(ProblemBase::Problem),
        ["pymoo", "core", "problem", "ElementwiseProblem"] => Some(ProblemBase::Elementwise),
        _ => None,
    }
}

fn inherits_problem(checker: &Checker<'_>, class: &StmtClassDef) -> bool {
    class
        .bases()
        .iter()
        .any(|expr| problem_base(checker, expr).is_some())
}

/// The innermost class around the current node.
fn enclosing_class<'a>(checker: &Checker<'a>) -> Option<&'a StmtClassDef> {
    checker
        .semantic()
        .current_statements()
        .find_map(Stmt::as_class_def_stmt)
}

/// Match `super().__init__(...)`.
fn is_super_init(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let Expr::Attribute(init) = &*call.func else {
        return false;
    };
    init.attr.as_str() == "__init__"
        && matches!(
            &*init.value,
            Expr::Call(parent) if parent.arguments.is_empty()
                && checker.semantic().match_builtin_expr(&parent.func, "super")
        )
}

/// Returns `true` if the current node is in code that supports several `pymoo` versions, or that
/// expects an error.
fn in_compat_code(checker: &Checker<'_>) -> bool {
    in_code_for_several_versions(checker, is_compat_exception)
}

fn in_code_for_several_versions(checker: &Checker<'_>, is_caught: fn(&str) -> bool) -> bool {
    in_error_check(checker)
        || checker
            .semantic()
            .current_statements()
            .any(|stmt| match stmt {
                Stmt::If(branch) => {
                    let test = checker.slice(&*branch.test);
                    ["__version__", "parse_version", "pymoo_version", "PYMOO"]
                        .iter()
                        .any(|marker| test.contains(marker))
                }
                Stmt::Try(block) if !block.is_star => block.handlers.iter().any(|handler| {
                    let ExceptHandler::ExceptHandler(handler) = handler;
                    handler
                        .type_
                        .as_deref()
                        .is_none_or(|caught| mentions(caught, is_caught))
                }),
                _ => false,
            })
}

/// Returns `true` if the current node is in a `with` block that expects an error or a warning.
fn in_error_check(checker: &Checker<'_>) -> bool {
    checker.semantic().current_statements().any(|stmt| {
        matches!(
            stmt,
            Stmt::With(block)
                if block.items.iter().any(|item| mentions(&item.context_expr, is_error_check))
        )
    })
}

fn mentions(expr: &Expr, pred: fn(&str) -> bool) -> bool {
    any_over_expr(expr, |expr| match expr {
        Expr::Name(name) => pred(name.id.as_str()),
        Expr::Attribute(attr) => pred(attr.attr.as_str()),
        _ => false,
    })
}

// The spec has no word boundary here, so `BaseException` counts as `Exception`.
fn is_compat_exception(name: &str) -> bool {
    [
        "ImportError",
        "ModuleNotFoundError",
        "AttributeError",
        "TypeError",
        "ValueError",
        "Exception",
    ]
    .iter()
    .any(|caught| name.contains(caught))
}

fn is_error_check(name: &str) -> bool {
    matches!(
        name,
        "raises"
            | "warns"
            | "assertRaises"
            | "assertRaisesRegex"
            | "assertWarns"
            | "assertWarnsRegex"
    )
}
