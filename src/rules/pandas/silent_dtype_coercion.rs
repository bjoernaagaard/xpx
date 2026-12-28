use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{enclosing_suite, is_pandas_function, numpy_member};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/silent-dtype-coercion",
    name: "silent-dtype-coercion",
    pack: Pack::Pandas,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Check invalid or fractional values before a cast changes or replaces them.",
};

/// Check a call to `to_numeric` or `astype`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let is_silent = if is_pandas_function(checker, &call.func, "to_numeric") {
        has_errors(call, "coerce")
    } else {
        matches!(call.func.as_ref(), Expr::Attribute(attr) if attr.attr.as_str() == "astype")
            && (has_errors(call, "ignore") || truncates_parsed_numbers(checker, call))
    };
    if is_silent {
        checker.report(
            &RULE,
            call.range(),
            "Check invalid or fractional values before casting so they are not silently changed \
             or replaced.",
        );
    }
}

fn has_errors(call: &ExprCall, choice: &str) -> bool {
    call.arguments.find_keyword("errors").is_some_and(
        |errors| matches!(&errors.value, Expr::StringLiteral(text) if text.value.to_str() == choice),
    )
}

/// `pd.to_numeric(x).astype(int)`, or `s.astype(int)` after `s = pd.to_numeric(x)`.
fn truncates_parsed_numbers<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> bool {
    let (Expr::Attribute(astype), [dtype], []) = (
        call.func.as_ref(),
        call.arguments.args.as_ref(),
        call.arguments.keywords.as_ref(),
    ) else {
        return false;
    };
    is_integer_dtype(checker, dtype)
        && (is_parsed_numbers(checker, &astype.value)
            || is_assigned_parsed_numbers(checker, &astype.value))
}

fn is_parsed_numbers(checker: &Checker<'_>, expr: &Expr) -> bool {
    matches!(expr, Expr::Call(call) if is_pandas_function(checker, &call.func, "to_numeric"))
}

/// Returns `true` if an earlier statement of the same block assigns `pd.to_numeric(...)` to
/// `series`.
fn is_assigned_parsed_numbers<'a>(checker: &Checker<'a>, series: &'a Expr) -> bool {
    let semantic = checker.semantic();
    let statement = semantic.current_statement();
    if !matches!(
        statement,
        Stmt::Expr(_) | Stmt::Assign(_) | Stmt::AnnAssign(_) | Stmt::AugAssign(_)
    ) {
        return false;
    }
    let series = ComparableExpr::from(series);
    semantic
        .current_statement_id()
        .and_then(|id| enclosing_suite(checker, statement, id))
        .is_some_and(|suite| {
            suite
                .iter()
                .take_while(|sibling| sibling.start() < statement.start())
                .filter_map(Stmt::as_assign_stmt)
                .any(|assign| {
                    matches!(assign.targets.as_slice(), [target] if ComparableExpr::from(target) == series)
                        && is_parsed_numbers(checker, &assign.value)
                })
        })
}

/// `int`, `"int64"`, `"uint8"` or `np.int32`. The nullable `"Int64"` keeps missing values.
fn is_integer_dtype<'a>(checker: &Checker<'a>, dtype: &'a Expr) -> bool {
    match dtype {
        Expr::StringLiteral(name) => is_integer_name(name.value.to_str()),
        _ => {
            checker.semantic().match_builtin_expr(dtype, "int")
                || numpy_member(checker, dtype)
                    .is_some_and(|name| is_integer_name(name) && !name.ends_with("int"))
        }
    }
}

fn is_integer_name(name: &str) -> bool {
    let name = name.strip_prefix('u').unwrap_or(name);
    matches!(name, "int" | "int8" | "int16" | "int32" | "int64")
}
