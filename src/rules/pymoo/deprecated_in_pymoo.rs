use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Alias, Expr, ExprAttribute, ExprCall, StmtImportFrom};
use ruff_text_size::Ranged;

use super::{
    assigned_values, in_deprecated_compat_code, in_error_check, is_minimize_call, split_import,
};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/deprecated-in-pymoo",
    name: "deprecated-in-pymoo",
    pack: Pack::Pymoo,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace imports and population keys that pymoo deprecated.",
};

const RUNNER: &str = "StarmapParallelization";
const RUNNER_HOME: &str = "pymoo.parallelization";
const RUNNER_MOVED: &str = "StarmapParallelization moved to pymoo.parallelization in pymoo \
                            0.6.1.6. The import from pymoo.core.problem raises ImportError on \
                            0.6.1.6 and DeprecationWarning on 0.6.2. Import it from \
                            pymoo.parallelization, which gives the same class.";

pub fn check_import(checker: &mut Checker<'_>, import: &StmtImportFrom) {
    if import.level != 0 || import.module.as_deref() != Some("pymoo.core.problem") {
        return;
    }
    let is_runner = |alias: &Alias| alias.name.as_str() == RUNNER;
    if !import.names.iter().any(is_runner) || in_deprecated_compat_code(checker) {
        return;
    }
    let has_comment = checker
        .indexer()
        .comment_ranges()
        .intersects(import.range());
    let mut fix = if import.names.iter().all(is_runner) {
        import.module.as_ref().map(|module| {
            let edit = Edit::range_replacement(RUNNER_HOME.to_owned(), module.range());
            if !has_comment && matches!(&*import.names, [alias] if alias.asname.is_none()) {
                Fix::safe_edit(edit)
            } else {
                Fix::unsafe_edit(edit)
            }
        })
    } else {
        split_import(checker, import, |alias| {
            is_runner(alias).then_some(RUNNER_HOME)
        })
    };
    if let [alias] = &*import.names
        && alias.asname.is_none()
        && !has_comment
    {
        checker.report_full(
            RULE.since("0.6.1.6").replacement(&[0, 6, 1, 6]),
            RULE.severity,
            import.range(),
            RUNNER_MOVED,
            fix,
        );
        return;
    }
    for alias in import.names.iter().filter(|alias| is_runner(alias)) {
        // One replacement serves every import of the class, so only the first of them carries it.
        checker.report_full(
            RULE.since("0.6.1.6").replacement(&[0, 6, 1, 6]),
            RULE.severity,
            alias.name.range(),
            RUNNER_MOVED,
            fix.take(),
        );
    }
}

/// Report the key `"feasible"` given to `get` of a population.
pub fn check_key<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Expr::Attribute(method) = &*call.func else {
        return;
    };
    let arguments = &call.arguments;
    if method.attr.as_str() != "get"
        || !arguments.keywords.is_empty()
        || !arguments.args.iter().all(Expr::is_string_literal_expr)
        || !arguments.args.iter().any(is_feasible_key)
    {
        return;
    }
    let on_a_result = is_population_of_a_result(checker, &method.value);
    if !(on_a_result || is_named_like_a_population(checker, &method.value))
        || in_error_check(checker)
    {
        return;
    }
    let message = if on_a_result {
        "The key \"feasible\" is deprecated since pymoo 0.6.1.2 and raises a DeprecationWarning \
         for every individual, 40 for a population of 20. Write \"FEAS\", which returns the same \
         array."
    } else {
        "The key \"feasible\" is deprecated on a pymoo population since 0.6.1.2 and raises a \
         DeprecationWarning for every individual, 40 for a population of 20. Write \"FEAS\", which \
         returns the same array."
    };
    for key in arguments.args.iter().filter(|key| is_feasible_key(key)) {
        let fix = if on_a_result { rename_key(key) } else { None };
        checker.report_full(
            RULE.since("0.6.1.2").replacement(&[0, 6, 0]),
            RULE.severity,
            key.range(),
            message,
            fix,
        );
    }
}

fn is_feasible_key(key: &Expr) -> bool {
    matches!(key, Expr::StringLiteral(key) if key.value.to_str() == "feasible")
}

/// Replace the text and keep the quotes, which can matter inside an f-string.
fn rename_key(key: &Expr) -> Option<Fix> {
    let literal = key.as_string_literal_expr()?.as_single_part_string()?;
    Some(Fix::safe_edit(Edit::range_replacement(
        "FEAS".to_owned(),
        literal.content_range(),
    )))
}

/// Returns `true` for `res.pop`, `res.opt` and `res.off` if `res` only holds results of `minimize`.
fn is_population_of_a_result<'a>(checker: &Checker<'a>, object: &'a Expr) -> bool {
    let Expr::Attribute(ExprAttribute { value, attr, .. }) = object else {
        return false;
    };
    matches!(attr.as_str(), "pop" | "opt" | "off")
        && checker.all_assignments_match(
            value,
            |value| matches!(value, Expr::Call(call) if is_minimize_call(checker, call)),
        )
}

fn is_named_like_a_population(checker: &Checker<'_>, object: &Expr) -> bool {
    let name = match object {
        Expr::Name(name) => name.id.as_str(),
        Expr::Attribute(attribute) => attribute.attr.as_str(),
        _ => return false,
    };
    matches!(name, "pop" | "opt" | "off" | "population")
        && !(object.is_name_expr()
            && assigned_values(checker, name).any(|value| is_dictionary(checker, value)))
}

fn is_dictionary(checker: &Checker<'_>, value: &Expr) -> bool {
    match value {
        Expr::Dict(_) | Expr::DictComp(_) => true,
        Expr::Call(call) => {
            let semantic = checker.semantic();
            semantic.match_builtin_expr(&call.func, "dict")
                || semantic
                    .resolve_qualified_name(&call.func)
                    .is_some_and(|path| {
                        matches!(
                            path.segments(),
                            [root @ "collections", _] | [root @ "json", "load" | "loads"]
                                if checker.resolves_unambiguously_to_module(&call.func, root)
                        )
                    })
        }
        _ => false,
    }
}
