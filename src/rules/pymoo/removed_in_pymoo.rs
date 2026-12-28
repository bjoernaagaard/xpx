use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Alias, Expr, ExprCall, Stmt, StmtImportFrom};
use ruff_python_trivia::indentation_at_offset;
use ruff_source_file::LineRanges;
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::FxHashSet;

use super::in_compat_code;
use super::removed_modules::{Move, removed_module};
use super::removed_names::{Change, factory_home, factory_replacement, removed_name};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/removed-in-pymoo",
    name: "removed-in-pymoo",
    pack: Pack::Pymoo,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace modules, names and options removed from pymoo.",
};

const FACTORY: &str = "pymoo.factory";
const FACTORY_REMOVED: &str =
    "pymoo.factory was removed in pymoo 0.6.1, and the import raises ModuleNotFoundError.";

/// An imported name that is no longer in the module it is imported from.
struct Finding<'a> {
    alias: &'a Alias,
    message: String,
    /// The module that holds the name now.
    target: Option<&'static str>,
}

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    check_termination_name(checker, call);
    check_indicator_calc(checker, call);
}

pub fn check_import(checker: &mut Checker<'_>, stmt: &Stmt) {
    match stmt {
        Stmt::Import(import) => {
            for alias in &import.names {
                if let Some(message) = module_message(alias.name.as_str())
                    && !in_compat_code(checker)
                {
                    checker.report(&RULE, alias.name.range(), message);
                }
            }
        }
        Stmt::ImportFrom(import) if import.level == 0 => check_import_from(checker, import),
        _ => {}
    }
}

fn module_message(module: &str) -> Option<String> {
    if module == FACTORY {
        return Some(format!(
            "{FACTORY_REMOVED} Build each object from its class."
        ));
    }
    let (release, _) = removed_module(module)?;
    Some(format!(
        "{} {}",
        module_removed(module, release.version),
        release.hint
    ))
}

fn module_removed(module: &str, version: &str) -> String {
    format!("{module} was removed in pymoo {version}, and the import raises ModuleNotFoundError.")
}

fn check_import_from(checker: &mut Checker<'_>, import: &StmtImportFrom) {
    let Some(module) = &import.module else {
        return;
    };
    if let Some((release, moved)) = removed_module(module.as_str()) {
        if in_compat_code(checker) {
            return;
        }
        let removed = module_removed(module.as_str(), release.version);
        let new_home = moved.filter(|entry| import.names.iter().all(|a| entry.has(&a.name)));
        let message = match new_home {
            Some(Move {
                new,
                dropped: Some(dropped),
                ..
            }) => format!("{removed} Import from {new}. pymoo 0.6.2 has no {dropped}."),
            Some(Move { new, .. }) => format!("{removed} Import from {new}."),
            None => format!("{removed} {}", release.hint),
        };
        let fix = new_home.map(|entry| replace_module(module.range(), entry.new));
        checker.report_full(&RULE, RULE.severity, module.range(), message, fix);
        return;
    }
    let findings: Vec<Finding<'_>> = if module.as_str() == FACTORY {
        import.names.iter().map(factory_finding).collect()
    } else {
        import
            .names
            .iter()
            .filter_map(|alias| name_finding(module.as_str(), alias))
            .collect()
    };
    if !findings.is_empty() && !in_compat_code(checker) {
        report_names(checker, import, module.range(), findings);
    }
}

fn factory_finding(alias: &Alias) -> Finding<'_> {
    let name = alias.name.as_str();
    let target = factory_home(name);
    let message = if target.is_some() {
        format!(
            "{FACTORY_REMOVED} Import get_problem from pymoo.problems, get_termination from \
             pymoo.termination and get_reference_directions from pymoo.util.ref_dirs."
        )
    } else if let Some(replacement) = factory_replacement(name) {
        replacement.to_owned()
    } else {
        format!("{FACTORY_REMOVED} Build each object from its class.")
    };
    Finding {
        alias,
        message,
        target,
    }
}

fn name_finding<'a>(module: &str, alias: &'a Alias) -> Option<Finding<'a>> {
    let removed = removed_name(module, alias.name.as_str())?;
    let gone = format!(
        "{} is not in {module} since pymoo {}, and the import raises ImportError.",
        alias.name, removed.since
    );
    let (message, target) = match removed.change {
        Change::Moved(target) => (format!("{gone} Import it from {target}."), Some(target)),
        Change::Gone(Some(hint)) => (format!("{gone} {hint}"), None),
        Change::Gone(None) => (gone, None),
    };
    Some(Finding {
        alias,
        message,
        target,
    })
}

/// Report each finding, or the whole statement if one new module on one line can serve it.
fn report_names(
    checker: &mut Checker<'_>,
    import: &StmtImportFrom,
    module: TextRange,
    findings: Vec<Finding<'_>>,
) {
    let new_home = findings[0].target.filter(|target| {
        findings.len() == import.names.len() && findings.iter().all(|f| f.target == Some(*target))
    });
    // One replacement serves every moved name, so only the first of them carries it.
    let mut fix = match new_home {
        Some(target) => Some(replace_module(module, target)),
        None => split_import(checker, import, module, &findings),
    };
    if let Some(target) = new_home {
        let whole_statement = if import
            .module
            .as_ref()
            .is_some_and(|m| m.as_str() == FACTORY)
        {
            (import.names.len() == 1 && findings[0].alias.asname.is_none()).then(|| {
                format!(
                    "{FACTORY_REMOVED} Import {} from {target}.",
                    findings[0].alias.name
                )
            })
        } else {
            is_one_plain_line(checker, import).then(|| findings[0].message.clone())
        };
        if let Some(message) = whole_statement {
            checker.report_full(&RULE, RULE.severity, import.range(), message, fix);
            return;
        }
    }
    for finding in findings {
        let fix = finding.target.and_then(|_| fix.take());
        checker.report_full(
            &RULE,
            RULE.severity,
            finding.alias.name.range(),
            finding.message,
            fix,
        );
    }
}

fn is_one_plain_line(checker: &Checker<'_>, import: &StmtImportFrom) -> bool {
    !checker.source().contains_line_break(import.range())
        && !checker
            .tokens()
            .in_range(import.range())
            .iter()
            .any(|token| token.kind() == TokenKind::Lpar)
}

fn replace_module(module: TextRange, target: &str) -> Fix {
    Fix::unsafe_edit(Edit::range_replacement(target.to_owned(), module))
}

/// Import every moved name from its new module, and leave the other names in place.
fn split_import(
    checker: &Checker<'_>,
    import: &StmtImportFrom,
    module: TextRange,
    findings: &[Finding<'_>],
) -> Option<Fix> {
    if checker
        .indexer()
        .comment_ranges()
        .intersects(import.range())
    {
        return None;
    }
    let old_module = checker.slice(module);
    let mut groups: Vec<(&str, Vec<String>)> = Vec::new();
    let mut bound_names = FxHashSet::default();
    let target_of = |alias: &Alias| {
        findings
            .iter()
            .find(|finding| finding.alias.range() == alias.range())
            .and_then(|finding| finding.target)
    };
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

fn statement_separator(checker: &Checker<'_>, import: &StmtImportFrom) -> String {
    let source = checker.source();
    match indentation_at_offset(import.start(), source) {
        Some(indentation)
            if checker
                .indexer()
                .preceded_by_continuations(import.start(), source)
                .is_none() =>
        {
            format!("{}{indentation}", checker.stylist().line_ending().as_str())
        }
        _ => "; ".to_owned(),
    }
}

/// Report a name that `get_termination` and `minimize` no longer accept.
fn check_termination_name(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(function) = checker.semantic().resolve_qualified_name(&call.func) else {
        return;
    };
    let name = match function.segments() {
        ["pymoo", .., "get_termination"] => call.arguments.args.first(),
        ["pymoo", "optimize", "minimize"] => {
            let Some(Expr::Tuple(termination)) =
                call.arguments.find_argument_value("termination", 2)
            else {
                return;
            };
            termination.elts.first()
        }
        _ => return,
    };
    let Some(name) = name.filter(|name| is_removed_termination(name)) else {
        return;
    };
    if !checker.resolves_unambiguously_to_module(&call.func, "pymoo") || in_compat_code(checker) {
        return;
    }
    let message = format!(
        "{} is not a termination name since pymoo 0.6.0, and it raises Exception with the text \
         \"Termination not found.\" The names are n_gen, n_iter, n_eval, n_evals, time, fmin, soo \
         and moo. For a tolerance, build DefaultSingleObjectiveTermination or \
         DefaultMultiObjectiveTermination from pymoo.termination.default, which take xtol, cvtol, \
         ftol, period, n_max_gen and n_max_evals.",
        checker.slice(name)
    );
    checker.report(&RULE, name.range(), message);
}

fn is_removed_termination(name: &Expr) -> bool {
    matches!(name, Expr::StringLiteral(literal) if matches!(
        literal.value.to_str(),
        "igd"
            | "x_tol"
            | "xtol"
            | "f_tol"
            | "ftol"
            | "f_tol_s"
            | "ftol_s"
            | "default"
            | "default_multi"
            | "default_single"
    ))
}

/// Report `calc` on an indicator that the call builds, or on a name that only holds indicators.
fn check_indicator_calc<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Expr::Attribute(method) = &*call.func else {
        return;
    };
    if method.attr.as_str() != "calc" {
        return;
    }
    let is_indicator = builds_indicator(checker, &method.value)
        || checker.all_assignments_match(&method.value, |value| builds_indicator(checker, value));
    if !is_indicator || in_compat_code(checker) {
        return;
    }
    let object = checker.slice(&*method.value);
    let arguments = checker.slice(&call.arguments);
    let message = format!(
        "An indicator has no calc since pymoo 0.5.0, and the call raises AttributeError. Write \
         {object}.do{arguments}. From pymoo 0.6.0 on the object can also be called, as in \
         {object}{arguments}."
    );
    let fix = Fix::unsafe_edit(Edit::range_replacement(
        "do".to_owned(),
        method.attr.range(),
    ));
    checker.report_with_fix(&RULE, call.range(), message, fix);
}

fn builds_indicator(checker: &Checker<'_>, expr: &Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    let Some(class) = checker.semantic().resolve_qualified_name(&call.func) else {
        return false;
    };
    matches!(
        class.segments(),
        [
            "pymoo",
            "indicators" | "performance_indicator" | "factory",
            ..,
            "GD" | "GDPlus"
                | "IGD"
                | "IGDPlus"
                | "HV"
                | "Hypervolume"
                | "RMetric"
                | "get_performance_indicator"
        ]
    ) && checker.resolves_unambiguously_to_module(&call.func, "pymoo")
}
