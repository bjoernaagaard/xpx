mod algorithm_read_after_minimize;
mod constraint_not_declared;
mod decision_weights;
mod deprecated_in_pymoo;
mod elementwise_runner;
mod evaluate_indexing;
mod evaluate_returns_value;
mod has_terminated_assignment;
mod hv_reference_point;
mod ignored_problem_keyword;
mod indicator_normalize_ignored;
mod minimize_ignored_keyword;
mod moead_arguments;
mod mutation_prob_per_individual;
mod n_constr_keyword;
mod numpy_seed_ignored;
mod objectives_stacked_by_row;
mod positional_problem_bounds;
mod removed_in_pymoo;
mod removed_modules;
mod removed_names;
mod reused_algorithm_without_copy;
mod setup_positional_termination;
mod unread_history;
mod unseeded_run;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::{any_over_body, any_over_expr, is_const_false};
use ruff_python_ast::name::QualifiedName;
use ruff_python_ast::token::{TokenKind, parenthesized_range};
use ruff_python_ast::{
    Alias, Arguments, ExceptHandler, Expr, ExprAttribute, ExprCall, Keyword, ModModule, Stmt,
    StmtClassDef, StmtImportFrom,
};
use ruff_python_semantic::{BindingKind, Imported};
use ruff_python_trivia::indentation_at_offset;
use ruff_text_size::Ranged;
use rustc_hash::FxHashSet;

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

// These variants advise different imports on either side of the runner move.
// Ordinary checks have no target and retain their original combined advice.
fn runner_variant(
    checker: &Checker<'_>,
    rule: &'static RuleMeta,
) -> (crate::upgrade::Variant, &'static str) {
    let targets = &checker.config().targets;
    if targets.before("pymoo", "0.6.1.6") {
        (
            rule.bounded(Some("0.6"), Some("0.6.1.6")),
            "pymoo.core.problem",
        )
    } else if targets.get("pymoo").is_some() {
        (rule.since("0.6.1.6"), "pymoo.parallelization")
    } else {
        (
            rule.into(),
            "pymoo.parallelization, or from pymoo.core.problem before pymoo 0.6.1.6",
        )
    }
}

pub const RULES: &[&RuleMeta] = &[
    &algorithm_read_after_minimize::RULE,
    &constraint_not_declared::RULE,
    &decision_weights::RULE,
    &deprecated_in_pymoo::RULE,
    &elementwise_runner::RULE,
    &evaluate_indexing::RULE,
    &evaluate_returns_value::RULE,
    &has_terminated_assignment::RULE,
    &hv_reference_point::RULE,
    &ignored_problem_keyword::RULE,
    &indicator_normalize_ignored::RULE,
    &minimize_ignored_keyword::RULE,
    &moead_arguments::RULE,
    &mutation_prob_per_individual::RULE,
    &n_constr_keyword::RULE,
    &numpy_seed_ignored::RULE,
    &objectives_stacked_by_row::RULE,
    &positional_problem_bounds::RULE,
    &removed_in_pymoo::RULE,
    &reused_algorithm_without_copy::RULE,
    &setup_positional_termination::RULE,
    &unread_history::RULE,
    &unseeded_run::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[(
    "pymoo/constraint-not-declared",
    "Both variants have only a legacy fix plan, which asks for the number of constraints. A guessed \
     count can still raise.",
)];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[
    (
        "pymoo/deprecated-in-pymoo",
        FixSafety::Unsafe,
        "Without a declared minimum pymoo floor, pymoo.parallelization (0.6.1.6+) and FEAS \
         (0.6.0+) break older releases, so those variants default to unsafe until a floor is declared.",
    ),
    (
        "pymoo/n-constr-keyword",
        FixSafety::Unsafe,
        "In pymoo 0.6.x, `Problem(n_constr=...)` populates `self.data[\"n_constr\"]` while `n_ieq_constr=` leaves `self.data` empty, so this rename remains unconditionally unsafe.",
    ),
];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if checker.is_rule_enabled(&removed_in_pymoo::RULE) {
        removed_in_pymoo::check_import(checker, stmt);
    }
    match stmt {
        Stmt::ImportFrom(import) if checker.is_rule_enabled(&deprecated_in_pymoo::RULE) => {
            deprecated_in_pymoo::check_import(checker, import);
        }
        Stmt::Assign(assign) => {
            if checker.is_rule_enabled(&constraint_not_declared::RULE) {
                constraint_not_declared::check(checker, assign);
            }
            if checker.is_rule_enabled(&has_terminated_assignment::RULE) {
                has_terminated_assignment::check(checker, assign);
            }
            if checker.is_rule_enabled(&objectives_stacked_by_row::RULE) {
                objectives_stacked_by_row::check(checker, assign);
            }
        }
        Stmt::FunctionDef(function)
            if function.name.as_str() == "_evaluate"
                && checker.is_rule_enabled(&evaluate_indexing::RULE) =>
        {
            evaluate_indexing::check(checker, function);
        }
        Stmt::Return(statement) if checker.is_rule_enabled(&evaluate_returns_value::RULE) => {
            evaluate_returns_value::check(checker, statement);
        }
        _ => {}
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
    if checker.is_rule_enabled(&deprecated_in_pymoo::RULE) {
        deprecated_in_pymoo::check_key(checker, call);
    }
    if checker.is_rule_enabled(&elementwise_runner::RULE) {
        elementwise_runner::check(checker, call);
    }
    if checker.is_rule_enabled(&numpy_seed_ignored::RULE) {
        numpy_seed_ignored::check(checker, call);
    }
    if checker.is_rule_enabled(&setup_positional_termination::RULE) {
        setup_positional_termination::check(checker, call);
    }
    check_pymoo_call(checker, call);
    if !call.arguments.is_empty() && is_problem_init(checker, call) {
        check_problem_init(checker, call);
    }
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
        ["pymoo", "indicators", "hv", "HV" | "Hypervolume"]
            if checker.is_rule_enabled(&hv_reference_point::RULE) =>
        {
            hv_reference_point::check(checker, call);
        }
        [
            "pymoo",
            "indicators",
            _,
            "GD" | "GDPlus" | "IGD" | "IGDPlus",
        ] if checker.is_rule_enabled(&indicator_normalize_ignored::RULE) => {
            indicator_normalize_ignored::check(checker, call);
        }
        ["pymoo", "optimize", "minimize"] => check_minimize(checker, call),
        ["pymoo", "algorithms", .., "MOEAD" | "ParallelMOEAD"]
            if checker.is_rule_enabled(&moead_arguments::RULE) =>
        {
            moead_arguments::check(checker, call);
        }
        [
            "pymoo",
            "operators",
            "mutation",
            _,
            "PM" | "PolynomialMutation" | "BFM" | "BitflipMutation" | "GM" | "GaussianMutation",
        ] if checker.is_rule_enabled(&mutation_prob_per_individual::RULE) => {
            mutation_prob_per_individual::check(checker, call);
        }
        _ => {}
    }
}

/// Check a call of `pymoo.optimize.minimize`.
fn check_minimize(checker: &mut Checker<'_>, call: &ExprCall) {
    if checker.is_rule_enabled(&minimize_ignored_keyword::RULE) {
        minimize_ignored_keyword::check(checker, call);
    }
    if checker.is_rule_enabled(&reused_algorithm_without_copy::RULE) {
        reused_algorithm_without_copy::check(checker, call);
    }
    if checker.is_rule_enabled(&unread_history::RULE) {
        unread_history::check(checker, call);
    }
    if checker.is_rule_enabled(&unseeded_run::RULE) {
        unseeded_run::check(checker, call);
    }
}

/// Check a call that sets up a `Problem` or an `ElementwiseProblem`.
fn check_problem_init(checker: &mut Checker<'_>, call: &ExprCall) {
    if checker.is_rule_enabled(&ignored_problem_keyword::RULE) {
        ignored_problem_keyword::check(checker, call);
    }
    if checker.is_rule_enabled(&n_constr_keyword::RULE) {
        n_constr_keyword::check(checker, call);
    }
    if checker.is_rule_enabled(&positional_problem_bounds::RULE) {
        positional_problem_bounds::check(checker, call);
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

/// Returns `true` for a call of `minimize` that visibly gets no seed, also not on its algorithm.
fn is_unseeded_run(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let arguments = &call.arguments;
    let passes_seed = |value: &Expr| {
        any_over_expr(
            value,
            |expr| matches!(expr, Expr::Call(call) if call.arguments.find_keyword("seed").is_some()),
        )
    };
    is_minimize_call(checker, call)
        && !has_unpacked_keywords(arguments)
        && !arguments.args.iter().any(Expr::is_starred_expr)
        && !["seed", "random_state", "random_seed"]
            .iter()
            .any(|name| arguments.find_keyword(name).is_some())
        && !arguments
            .iter_source_order()
            .any(|argument| passes_seed(argument.value()))
        && !matches!(
            arguments.find_argument_value("algorithm", 1),
            Some(Expr::Name(algorithm))
                if assigned_values(checker, algorithm.id.as_str()).any(passes_seed)
        )
}

/// Resolve `expr` to the name of a member of `numpy.random`.
fn numpy_random_member<'a: 'e, 'e>(checker: &Checker<'a>, expr: &'e Expr) -> Option<&'e str> {
    let path = checker.semantic().resolve_qualified_name(expr)?;
    match path.segments() {
        ["numpy", "random", member] if checker.resolves_unambiguously_to_module(expr, "numpy") => {
            Some(member)
        }
        _ => None,
    }
}

/// Add `keyword`, written as `name=value`, after the last argument of a call.
fn append_keyword(checker: &Checker<'_>, arguments: &Arguments, keyword: &str) -> Option<Edit> {
    // A generator without its own parentheses must be the only argument.
    if matches!(&*arguments.args, [Expr::Generator(generator)] if !generator.parenthesized) {
        return None;
    }
    let last = checker
        .tokens()
        .in_range(arguments.range())
        .iter()
        .rev()
        .skip(1)
        .find(|token| !token.kind().is_trivia() && token.kind() != TokenKind::Comma)?;
    let separator = if arguments.is_empty() { "" } else { ", " };
    Some(Edit::insertion(format!("{separator}{keyword}"), last.end()))
}

/// Pass a positional argument under `name`.
fn name_argument(
    checker: &Checker<'_>,
    arguments: &Arguments,
    value: &Expr,
    name: &str,
) -> Option<Edit> {
    let parenthesized = parenthesized_range(value.into(), arguments.into(), checker.tokens());
    // `f(x := 1)` is invalid after `name=`.
    if value.is_named_expr() && parenthesized.is_none() {
        return None;
    }
    let start = parenthesized.unwrap_or(value.range()).start();
    Some(Edit::insertion(format!("{name}="), start))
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

fn inherits(checker: &Checker<'_>, class: &StmtClassDef, base: ProblemBase) -> bool {
    class
        .bases()
        .iter()
        .any(|expr| problem_base(checker, expr) == Some(base))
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

/// Match `Problem.__init__(...)` and `ElementwiseProblem.__init__(...)`.
fn is_named_problem_init(checker: &Checker<'_>, call: &ExprCall) -> bool {
    matches!(
        &*call.func,
        Expr::Attribute(init)
            if init.attr.as_str() == "__init__" && problem_base(checker, &init.value).is_some()
    )
}

/// Match a call that sets up a problem, in a subclass or by the name of the class.
fn is_problem_init(checker: &Checker<'_>, call: &ExprCall) -> bool {
    if is_named_problem_init(checker, call) || is_super_init(checker, call) {
        enclosing_class(checker).is_some_and(|class| inherits_problem(checker, class))
    } else {
        problem_base(checker, &call.func).is_some()
    }
}

/// Returns `true` if a call in the class, or the class statement itself, passes such a keyword.
fn class_passes_keyword(class: &StmtClassDef, pred: impl Fn(&Keyword) -> bool) -> bool {
    class.keywords().iter().any(&pred)
        || any_over_body(
            &class.body,
            |expr| matches!(expr, Expr::Call(call) if call.arguments.keywords.iter().any(&pred)),
        )
}

/// Returns `true` if a `Problem` class can be built to evaluate one solution at a time.
fn can_be_elementwise(class: &StmtClassDef) -> bool {
    class_passes_keyword(class, |kw| {
        matches!(
            kw.arg.as_deref(),
            Some("elementwise" | "elementwise_evaluation")
        ) && !is_const_false(&kw.value)
    }) || any_over_body(&class.body, |expr| {
        let Expr::Call(call) = expr else {
            return false;
        };
        has_unpacked_keywords(&call.arguments)
            && matches!(&*call.func, Expr::Attribute(init) if init.attr.as_str() == "__init__")
    })
}

/// Returns `true` if `name` is only bound by imports of that name from a module that `is_home`
/// accepts.
fn is_imported_from(checker: &Checker<'_>, name: &str, is_home: impl Fn(&[&str]) -> bool) -> bool {
    let semantic = checker.semantic();
    let Some(binding) = semantic.lookup_symbol(name).binding_id() else {
        return false;
    };
    semantic.scopes[semantic.binding(binding).scope]
        .get_all(name)
        .all(|id| {
            semantic.binding(id).as_any_import().is_some_and(|import| {
                matches!(
                    import.qualified_name().segments(),
                    [module @ .., member] if *member == name && is_home(module)
                )
            })
        })
}

/// The values that statements anywhere in the file assign to `name`, also by unpacking.
fn assigned_values<'c, 'a>(
    checker: &'c Checker<'a>,
    name: &'c str,
) -> impl Iterator<Item = &'a Expr> + 'c {
    let semantic = checker.semantic();
    semantic
        .scopes
        .iter()
        .flat_map(move |scope| scope.get_all(name))
        .map(|id| semantic.binding(id))
        .filter(|binding| matches!(binding.kind, BindingKind::Assignment))
        .filter_map(|binding| match binding.statement(semantic)? {
            Stmt::Assign(assign) => Some(&*assign.value),
            Stmt::AnnAssign(assign) => assign.value.as_deref(),
            _ => None,
        })
}

fn replace_import_module(import: &StmtImportFrom, target: &str) -> Option<Fix> {
    let module = import.module.as_ref()?;
    Some(Fix::unsafe_edit(Edit::range_replacement(
        target.to_owned(),
        module.range(),
    )))
}

/// Import every name that `target_of` moves from its new module, and leave the others in place.
fn split_import<'n>(
    checker: &Checker<'_>,
    import: &'n StmtImportFrom,
    target_of: impl Fn(&Alias) -> Option<&'n str>,
) -> Option<Fix> {
    if checker
        .indexer()
        .comment_ranges()
        .intersects(import.range())
    {
        return None;
    }
    let old_module = import.module.as_deref()?;
    let mut groups: Vec<(&str, Vec<String>)> = Vec::new();
    let mut bound_names = FxHashSet::default();
    for alias in &import.names {
        // Two imports of one name would swap which of them wins.
        if alias.name.as_str() == "*"
            || !bound_names.insert(alias.asname.as_ref().unwrap_or(&alias.name).as_str())
        {
            return None;
        }
        let target = target_of(alias).unwrap_or(old_module);
        let imported = match &alias.asname {
            Some(asname) => format!("{} as {asname}", alias.name),
            None => alias.name.to_string(),
        };
        match groups.iter_mut().find(|(group, _)| *group == target) {
            Some((_, names)) => names.push(imported),
            None => groups.push((target, vec![imported])),
        }
    }
    if groups.iter().all(|(group, _)| *group == old_module) {
        return None;
    }
    let statements: Vec<String> = groups
        .iter()
        .map(|(group, names)| format!("from {group} import {}", names.join(", ")))
        .collect();
    Some(Fix::unsafe_edit(Edit::range_replacement(
        statements.join(&statement_separator(checker, import)),
        import.range(),
    )))
}

/// The text between a new statement and `next`, the statement after it.
fn statement_separator(checker: &Checker<'_>, next: &impl Ranged) -> String {
    let source = checker.source();
    match indentation_at_offset(next.start(), source) {
        Some(indentation)
            if checker
                .indexer()
                .preceded_by_continuations(next.start(), source)
                .is_none() =>
        {
            format!("{}{indentation}", checker.stylist().line_ending().as_str())
        }
        _ => "; ".to_owned(),
    }
}

/// Like [`in_compat_code`], but a handler of `TypeError` or `ValueError` does not count, because a
/// deprecated form raises neither.
fn in_deprecated_compat_code(checker: &Checker<'_>) -> bool {
    in_code_for_several_versions(checker, |name| {
        [
            "ImportError",
            "ModuleNotFoundError",
            "AttributeError",
            "Exception",
        ]
        .iter()
        .any(|caught| name.contains(caught))
    })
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
