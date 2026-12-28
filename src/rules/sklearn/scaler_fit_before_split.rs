use super::{following, has_call, member, same, single_arg, single_use};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::own_line_indentation;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, Stmt};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/scaler-fit-before-split",
    name: "scaler-fit-before-split",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Fit scalers and imputers only on training rows.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, method: &ExprAttribute) {
    let Some(input) = single_arg(call) else {
        return;
    };
    let step = checker.slice(&*method.value).to_ascii_lowercase();
    if !["scal", "imput", "quantiletransformer", "powertransformer"]
        .iter()
        .any(|s| step.contains(s))
    {
        return;
    }
    let prepared = match checker.semantic().current_statement() {
        Stmt::Assign(a) if a.targets.len() == 1 && a.value.range() == call.range() => {
            a.targets.first()
        }
        Stmt::Expr(_) | Stmt::Assign(_) => None,
        _ => return,
    };
    if has_call(following(checker), |split| {
        split
            .arguments
            .find_positional(0)
            .is_some_and(|x| same(x, input) || prepared.is_some_and(|p| same(p, x)))
            && member(checker, &split.func, "model_selection") == Some("train_test_split")
    }) {
        let fix = after_split(checker, method, input, prepared);
        checker.report_full(
            &RULE,
            RULE.severity,
            call.range(),
            "Split the rows before fitting this scaler or imputer, or fit it inside a Pipeline.",
            fix,
        );
    }
}

fn after_split(
    checker: &Checker<'_>,
    method: &ExprAttribute,
    input: &Expr,
    prepared: Option<&Expr>,
) -> Option<Fix> {
    let stmt = checker.semantic().current_statement();
    let next = following(checker).first()?;
    let Stmt::Assign(a) = next else { return None };
    let [Expr::Tuple(out)] = a.targets.as_slice() else {
        return None;
    };
    let [Expr::Name(train), Expr::Name(test), ..] = out.elts.as_slice() else {
        return None;
    };
    let split = a.value.as_call_expr()?;
    let features = split.arguments.find_positional(0)?;
    let indent = own_line_indentation(checker, stmt)?;
    if member(checker, &split.func, "model_selection") != Some("train_test_split")
        || !input.is_name_expr()
        || own_line_indentation(checker, next)? != indent
        || checker.indexer().comment_ranges().intersects(stmt.range())
        || [stmt, next].iter().any(|s| {
            checker
                .indexer()
                .in_multi_statement_line(s, checker.source())
        })
    {
        return None;
    }
    let train = &train.id;
    let test = &test.id;
    let step = checker.slice(&*method.value);
    let nl = checker.stylist().line_ending().as_str();
    let mut edits = Vec::new();
    let post = match prepared {
        None if matches!(stmt,Stmt::Expr(e) if e.value.as_call_expr().is_some_and(|c|c.func.range()==method.range()))
            && same(features, input)
            && method.attr.as_str() == "fit"
            && method.value.is_name_expr() =>
        {
            format!("{step}.fit({train})")
        }
        Some(target)
            if method.attr.as_str() == "fit_transform"
                && same(features, target)
                && single_use(checker, &target.as_name_expr()?.id) =>
        {
            edits.push(Edit::range_replacement(
                checker.slice(input).into(),
                features.range(),
            ));
            let (prefix, scaler) = match &*method.value {
                Expr::Call(_) if checker.semantic().is_available("scaler") => {
                    ("scaler = ", "scaler")
                }
                Expr::Name(n) if !out.elts.iter().any(|x| same(x, &method.value)) => {
                    ("", n.id.as_str())
                }
                _ => return None,
            };
            format!(
                "{prefix}{step}.fit({train}){nl}{indent}{train} = {scaler}.transform({train}){nl}{indent}{test} = {scaler}.transform({test})"
            )
        }
        _ => return None,
    };
    edits.push(Edit::insertion(format!("{nl}{indent}{post}"), next.end()));
    Some(Fix::unsafe_edits(Edit::range_deletion(stmt.range()), edits))
}
