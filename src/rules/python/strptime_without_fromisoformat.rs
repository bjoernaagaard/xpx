use ruff_python_ast::{Expr, ExprAttribute, ExprCall, Stmt};
use ruff_python_semantic::Imported;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/strptime-without-fromisoformat",
    name: "strptime-without-fromisoformat",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Use date.fromisoformat or datetime.fromisoformat for ISO 8601 strings.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, attr: &ExprAttribute) {
    // Skip bare expression-statement validators (e.g. `datetime.strptime(s, "%Y-%m-%d")` used
    // solely to check exact format compliance, where fromisoformat accepts a different grammar).
    if matches!(
        checker.semantic().current_statement(),
        Stmt::Expr(expr_stmt) if expr_stmt.value.range() == call.range()
    ) {
        return;
    }
    if attr.attr.as_str() == "date" {
        check_date_call(checker, call, attr);
    } else if attr.attr.as_str() == "strptime" {
        check_strptime_call(checker, call, attr);
    }
}

enum StrptimeTarget {
    Bare,
    Qualified,
}

struct StrptimeMatch<'a> {
    target: StrptimeTarget,
    text: &'a Expr,
    is_date_only: bool,
}

fn match_strptime<'a>(
    checker: &Checker<'_>,
    call: &'a ExprCall,
    attr: &'a ExprAttribute,
) -> Option<StrptimeMatch<'a>> {
    if attr.attr.as_str() != "strptime" || !call.arguments.keywords.is_empty() {
        return None;
    }
    let [text, fmt_expr] = call.arguments.args.as_ref() else {
        return None;
    };
    if text.is_starred_expr() {
        return None;
    }
    let Expr::StringLiteral(fmt_lit) = fmt_expr else {
        return None;
    };
    let fmt = fmt_lit.value.to_str();
    if !is_iso_format(fmt) {
        return None;
    }
    if !is_datetime_class(checker, attr.value.as_ref()) {
        return None;
    }
    let target = match attr.value.as_ref() {
        Expr::Name(_) => StrptimeTarget::Bare,
        Expr::Attribute(_) => StrptimeTarget::Qualified,
        _ => return None,
    };
    Some(StrptimeMatch {
        target,
        text,
        is_date_only: fmt == "%Y-%m-%d",
    })
}

fn is_datetime_class(checker: &Checker<'_>, expr: &Expr) -> bool {
    let sem = checker.semantic();
    sem.matches_qualified_name(expr, &["datetime", "datetime"])
        && (checker.resolves_unambiguously_to_module(expr, "datetime")
            || sem
                .current_scopes()
                .any(ruff_python_semantic::Scope::uses_star_imports))
}

fn check_date_call(checker: &mut Checker<'_>, call: &ExprCall, attr: &ExprAttribute) {
    if !call.arguments.is_empty() {
        return;
    }
    let Expr::Call(inner_call) = attr.value.as_ref() else {
        return;
    };
    let Expr::Attribute(inner_attr) = inner_call.func.as_ref() else {
        return;
    };
    let Some(matched) = match_strptime(checker, inner_call, inner_attr) else {
        return;
    };
    if !matched.is_date_only {
        return;
    }
    if matches!(matched.target, StrptimeTarget::Bare) && !has_datetime_date_in_scope(checker) {
        return;
    }
    checker.report(
        &RULE,
        call.range(),
        format_message(checker.slice(matched.text)),
    );
}

fn check_strptime_call(checker: &mut Checker<'_>, call: &ExprCall, attr: &ExprAttribute) {
    let Some(matched) = match_strptime(checker, call, attr) else {
        return;
    };
    if matched.is_date_only && is_wrapped_in_date_call(checker, call) {
        let handled_by_outer = match matched.target {
            StrptimeTarget::Qualified => true,
            StrptimeTarget::Bare => has_datetime_date_in_scope(checker),
        };
        if handled_by_outer {
            return;
        }
    }
    checker.report(
        &RULE,
        call.range(),
        format_message(checker.slice(matched.text)),
    );
}

fn is_wrapped_in_date_call(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let mut exprs = checker.semantic().current_expressions();
    let _self_expr = exprs.next();
    let Some(Expr::Attribute(parent_attr)) = exprs.next() else {
        return false;
    };
    if parent_attr.attr.as_str() != "date" || parent_attr.value.range() != call.range() {
        return false;
    }
    matches!(
        exprs.next(),
        Some(Expr::Call(outer))
            if outer.func.range() == parent_attr.range() && outer.arguments.is_empty()
    )
}

fn has_datetime_date_in_scope(checker: &Checker<'_>) -> bool {
    let sem = checker.semantic();
    let Some(binding_id) = sem.lookup_symbol("date").binding_id() else {
        return false;
    };
    let binding = sem.binding(binding_id);
    binding
        .as_any_import()
        .is_some_and(|imp| imp.qualified_name().segments() == ["datetime", "date"])
        && sem.scopes[binding.scope].get_all("date").count() == 1
        && sem.rebinding_scopes(binding_id).is_none()
}

fn is_iso_format(fmt: &str) -> bool {
    let Some(rest) = fmt.strip_prefix("%Y-%m-%d") else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let Some(rest) = rest
        .strip_prefix("T%H:%M:%S")
        .or_else(|| rest.strip_prefix(" %H:%M:%S"))
    else {
        return false;
    };
    let rest = rest.strip_prefix(".%f").unwrap_or(rest);
    let rest = rest.strip_prefix("%z").unwrap_or(rest);
    rest.is_empty()
}

fn format_message(text: &str) -> String {
    format!(
        "This format is ISO 8601, which fromisoformat reads without a format. Consider date.fromisoformat({text}) or datetime.fromisoformat({text}) if inputs are strictly zero-padded ISO 8601 and accepting offsets/variants is acceptable."
    )
}
