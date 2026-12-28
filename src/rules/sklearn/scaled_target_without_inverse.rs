use super::{called, following, has_call, import_member, method, same, single_arg, single_use};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::own_line_indentation;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Stmt, StmtAssign};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/scaled-target-without-inverse",
    name: "scaled-target-without-inverse",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Restore the original target scale before scoring predictions.",
};

pub fn check(checker: &mut Checker<'_>, assignment: &StmtAssign) {
    let ([saved], Expr::Call(call)) = (assignment.targets.as_slice(), &*assignment.value) else {
        return;
    };
    let Some(input) = single_arg(call) else {
        return;
    };
    let target = match &*call.func {
        Expr::Attribute(m) if m.attr.as_str() == "fit_transform" => {
            let step = checker.slice(&*m.value).to_ascii_lowercase();
            if !["scal", "powertransformer", "quantiletransformer"]
                .iter()
                .any(|s| step.contains(s))
            {
                return;
            }
            match input {
                Expr::Call(reshape) if method(reshape) == Some("reshape") => {
                    let Expr::Attribute(m) = &*reshape.func else {
                        return;
                    };
                    &*m.value
                }
                _ => input,
            }
        }
        _ if matches!(called(call), Some("log" | "log1p")) => input,
        _ => return,
    };
    let Expr::Name(y) = target else { return };
    let (base, suffix) =
        y.id.split_once('_')
            .map_or((y.id.as_str(), None), |(base, s)| (base, Some(s)));
    if !matches!(base, "y" | "target" | "label")
        || !matches!(suffix, None | Some("train" | "test" | "val"))
        || has_call(checker.module_body(), |c| {
            matches!(
                called(c),
                Some("TransformedTargetRegressor" | "exp" | "expm1" | "inverse_transform")
            )
        })
    {
        return;
    }
    let fix = wrap_fit(checker, call, saved, target);
    checker.report_full(&RULE,RULE.severity,assignment.range(),"Wrap the target transform in a TransformedTargetRegressor or restore the original scale before scoring.",fix);
}

fn wrap_fit(
    checker: &Checker<'_>,
    transform: &ExprCall,
    saved: &Expr,
    target: &Expr,
) -> Option<Fix> {
    let stmt = checker.semantic().current_statement();
    let next = following(checker).first()?;
    let fit = match next {
        Stmt::Return(r) => r.value.as_deref()?.as_call_expr()?,
        Stmt::Assign(a) => a.value.as_call_expr()?,
        _ => return None,
    };
    let model = fit.func.as_attribute_expr()?;
    let [_, labels] = &*fit.arguments.args else {
        return None;
    };
    if model.attr.as_str() != "fit"
        || !same(saved, labels)
        || !single_use(checker, &saved.as_name_expr()?.id)
        || !matches!(
            &*model.value,
            Expr::Call(_) | Expr::Name(_) | Expr::Attribute(_)
        )
        || own_line_indentation(checker, stmt)? != own_line_indentation(checker, next)?
        || checker
            .indexer()
            .in_multi_statement_line(stmt, checker.source())
        || checker.indexer().comment_ranges().intersects(stmt.range())
    {
        return None;
    }
    let m = transform.func.as_attribute_expr()?;
    let options = match m.attr.as_str() {
        "log" | "log1p"
            if super::numpy_call(checker, transform, m.attr.as_str()) && m.value.is_name_expr() =>
        {
            let inverse = if m.attr.as_str() == "log" {
                "exp"
            } else {
                "expm1"
            };
            format!(
                "func={}, inverse_func={}.{inverse}",
                checker.slice(&*transform.func),
                checker.slice(&*m.value)
            )
        }
        "fit_transform"
            if matches!(
                &*m.value,
                Expr::Name(_) | Expr::Call(_) | Expr::Attribute(_)
            ) =>
        {
            format!("transformer={}", checker.slice(&*m.value))
        }
        _ => return None,
    };
    let import = import_member(
        checker,
        "sklearn.compose",
        "TransformedTargetRegressor",
        stmt.start(),
    )?;
    let wrapper = format!(
        "TransformedTargetRegressor(regressor={}, {options})",
        checker.slice(&*model.value)
    );
    let edits = [
        Edit::range_replacement(wrapper, model.value.range()),
        Edit::range_replacement(checker.slice(target).into(), labels.range()),
    ];
    Some(Fix::unsafe_edits(
        Edit::range_deletion(stmt.range()),
        edits.into_iter().chain(import),
    ))
}
