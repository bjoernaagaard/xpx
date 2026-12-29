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
use ruff_python_ast::{
    Expr, ExprAttribute, Stmt,
    helpers::{any_over_body, any_over_expr, any_over_stmt},
};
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
    {
        return;
    }
    let checks = failure_checks(checker);
    if checks.guarded {
        return;
    }
    let mut report = diagnostic(
        checker,
        &RULE,
        attr.range(),
        "skfolio can return FailedPortfolio after optimization fails. The measured failed portfolio had 3 NaN weights. Check for failure before using portfolio values.",
        &constructor.func,
    );
    // A single inserted check suppresses diagnostics throughout this scope.
    // Do not hide a second prediction or read a walrus target before it exists.
    if checks.predictions == 1 && prediction.end() <= checker.semantic().current_statement().start()
    {
        report.fix = guard(checker, attr);
    }
    checker.emit(report);
}

#[cfg(feature = "typed")]
#[derive(Clone, Copy, Default)]
pub(super) struct FailureChecks {
    guarded: bool,
    predictions: usize,
}

#[cfg(feature = "typed")]
fn failure_checks(checker: &mut Checker<'_>) -> FailureChecks {
    let function = checker.enclosing_function();
    let scope = function.map(Ranged::range);
    if let Some(checks) = checker.skfolio.failures.get(&scope) {
        return *checks;
    }
    let mut checks = FailureChecks::default();
    let mut inspect = |expr: &Expr| {
        if let Expr::Call(call) = expr
            && call
                .func
                .as_attribute_expr()
                .is_some_and(|method| method.attr.as_str() == "predict")
        {
            checks.predictions += 1;
        }
        function.is_some()
            && (expr.is_name_expr() || expr.is_attribute_expr())
            && skfolio(checker, expr) == Some("FailedPortfolio")
    };
    checks.guarded = if let Some(function) = function {
        any_over_body(&function.body, &mut inspect)
    } else {
        checker.module_body().iter().any(|stmt| {
            if matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
                return false;
            }
            any_over_stmt(stmt, &mut inspect);
            let Stmt::If(branch) = stmt else {
                return false;
            };
            any_over_expr(&branch.test, |expr| {
                let Expr::Call(call) = expr else {
                    return false;
                };
                checker
                    .semantic()
                    .match_builtin_expr(&call.func, "isinstance")
                    && call.arguments.find_positional(1).is_some_and(|base| {
                        any_over_expr(base, |item| {
                            skfolio(checker, item) == Some("FailedPortfolio")
                        })
                    })
            })
        })
    };
    checker.skfolio.failures.insert(scope, checks);
    checks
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
