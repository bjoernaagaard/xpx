use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/skfolio-unchecked-failed-portfolio",
    name: "skfolio-unchecked-failed-portfolio",
    pack: Pack::Skfolio,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Check for FailedPortfolio before consuming a non-raising prediction.",
};

#[cfg(feature = "typed")]
use super::typed::{boolean, diagnostic, import_fix, origin, skfolio};
#[cfg(feature = "typed")]
use crate::{checker::Checker, rules::arch::own_line_indentation};
#[cfg(feature = "typed")]
use ruff_diagnostics::{Edit, Fix};
#[cfg(feature = "typed")]
use ruff_python_ast::{Expr, ExprAttribute, Stmt, helpers::any_over_body};
#[cfg(feature = "typed")]
use ruff_text_size::Ranged;

#[cfg(feature = "typed")]
pub fn check<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
    let Some(prediction) = origin(checker, &attr.value) else {
        return;
    };
    let Some(method) = prediction.func.as_attribute_expr() else {
        return;
    };
    if method.attr.as_str() != "predict" {
        return;
    }
    let Some(estimator) = origin(checker, &method.value) else {
        return;
    };
    let constructor = if let Some(fit) = estimator.func.as_attribute_expr()
        && fit.attr.as_str() == "fit"
    {
        let Some(constructor) = origin(checker, &fit.value) else {
            return;
        };
        constructor
    } else {
        estimator
    };
    if boolean(constructor, "raise_on_failure") != Some(false)
        || !skfolio(checker, &constructor.func)
            .is_some_and(|name| super::SKFOLIO_OPTIMIZERS.contains(&name))
        || checks_failure(checker)
    {
        return;
    }
    let mut report = diagnostic(
        checker,
        &RULE,
        attr.range(),
        "skfolio can return FailedPortfolio after optimization fails. The measured failed portfolio had 3 NaN weights. Check for failure before using portfolio values.",
        &constructor.func,
    );
    report.fix = guard(checker, attr);
    checker.emit(report);
}

#[cfg(feature = "typed")]
fn checks_failure(checker: &Checker<'_>) -> bool {
    if let Some(function) = checker.enclosing_function() {
        return any_over_body(&function.body, |expr| {
            skfolio(checker, expr) == Some("FailedPortfolio")
        });
    }
    checker
        .module_body()
        .iter()
        .filter_map(Stmt::as_if_stmt)
        .any(|branch| {
            branch.test.as_call_expr().is_some_and(|call| {
                checker
                    .semantic()
                    .match_builtin_expr(&call.func, "isinstance")
                    && call
                        .arguments
                        .find_positional(1)
                        .is_some_and(|base| skfolio(checker, base) == Some("FailedPortfolio"))
            })
        })
}

#[cfg(feature = "typed")]
fn guard(checker: &Checker<'_>, attr: &ExprAttribute) -> Option<Fix> {
    let Expr::Name(name) = &*attr.value else {
        return None;
    };
    let stmt = checker.semantic().current_statement();
    if !matches!(stmt, Stmt::Return(_) | Stmt::Assign(_) | Stmt::Expr(_))
        || !checker.semantic().has_builtin_binding("isinstance")
        || !checker.semantic().has_builtin_binding("RuntimeError")
    {
        return None;
    }
    let indent = own_line_indentation(checker, stmt)?;
    let nl = checker.stylist().line_ending().as_str();
    let unit = checker.stylist().indentation().as_str();
    let book = &name.id;
    let text = format!(
        "if isinstance({book}, FailedPortfolio):{nl}{indent}{unit}raise RuntimeError({book}.optimization_error){nl}{indent}"
    );
    import_fix(
        checker,
        "skfolio.portfolio",
        "FailedPortfolio",
        Edit::insertion(text, stmt.start()),
    )
}
