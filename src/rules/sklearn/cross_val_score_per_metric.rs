use super::{following, import_member, member};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::any_over_body;
use ruff_python_ast::{Expr, ExprCall, Stmt, StmtAssign, comparable::ComparableExpr};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/cross-val-score-per-metric",
    name: "cross-val-score-per-metric",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Compute multiple metrics in a single cross_validate call.",
};

fn keyword<'a>(call: &'a ExprCall, key: &str) -> Option<ComparableExpr<'a>> {
    call.arguments
        .find_keyword(key)
        .map(|k| ComparableExpr::from(&k.value))
}

fn same_folds(checker: &Checker<'_>, first: &ExprCall, second: &ExprCall) -> bool {
    let Some(args) = second.arguments.args.get(..3) else {
        return false;
    };
    member(checker, &second.func, "model_selection") == Some("cross_val_score")
        && args
            .iter()
            .zip(&*first.arguments.args)
            .all(|(a, b)| ComparableExpr::from(a) == ComparableExpr::from(b))
        && keyword(first, "cv") == keyword(second, "cv")
        && keyword(first, "scoring") != keyword(second, "scoring")
}

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if call.arguments.args.len() < 3
        || !matches!(
            checker.semantic().current_statement(),
            Stmt::Assign(_) | Stmt::Expr(_) | Stmt::AnnAssign(_)
        )
    {
        return;
    }
    let later = following(checker);
    if !any_over_body(
        later,
        |expr| matches!(expr,Expr::Call(c) if same_folds(checker,call,c)),
    ) {
        return;
    }
    let fix = later.first().and_then(|next| merge(checker, call, next));
    checker.report_full(&RULE,RULE.severity,call.range(),"Each cross_val_score call refits the estimator on every fold. Pass all the metrics to one cross_validate call.",fix);
}

fn assignment(stmt: &Stmt) -> Option<(&StmtAssign, &str, &ExprCall, &str)> {
    let Stmt::Assign(a) = stmt else { return None };
    let [Expr::Name(target)] = a.targets.as_slice() else {
        return None;
    };
    let outer = a.value.as_call_expr()?;
    let (call, suffix) = match &*outer.func {
        Expr::Attribute(m) if m.attr.as_str() == "mean" && outer.arguments.is_empty() => {
            (m.value.as_call_expr()?, ".mean()")
        }
        _ => (outer, ""),
    };
    Some((a, &target.id, call, suffix))
}

fn metric(call: &ExprCall) -> Option<&str> {
    if call.arguments.args.len() != 3
        || call
            .arguments
            .keywords
            .iter()
            .any(|k| !matches!(k.arg.as_deref(), Some("cv" | "scoring")))
    {
        return None;
    }
    let s = call
        .arguments
        .find_keyword("scoring")?
        .value
        .as_string_literal_expr()?
        .value
        .to_str();
    (!s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')).then_some(s)
}

fn merge(checker: &Checker<'_>, call: &ExprCall, next: &Stmt) -> Option<Fix> {
    let (a, left, first, post1) = assignment(checker.semantic().current_statement())?;
    let (b, right, second, post2) = assignment(next)?;
    if first.range() != call.range()
        || !same_folds(checker, first, second)
        || left == right
        || !checker.semantic().is_available("scores")
        || checker.indexer().comment_ranges().intersects(a.range())
        || checker.indexer().comment_ranges().intersects(b.range())
    {
        return None;
    }
    let (one, two) = (metric(first)?, metric(second)?);
    let [model, x, y] = &*call.arguments.args else {
        return None;
    };
    if !call.arguments.args.iter().all(Expr::is_name_expr) {
        return None;
    }
    let cv = call
        .arguments
        .find_keyword("cv")
        .map_or(String::new(), |v| format!(", {}", checker.slice(v)));
    let combined = format!(
        r#"scores = cross_validate({}, {}, {}{cv}, scoring=["{one}", "{two}"])"#,
        checker.slice(model),
        checker.slice(x),
        checker.slice(y)
    );
    let results =
        format!(r#"{left}, {right} = scores["test_{one}"]{post1}, scores["test_{two}"]{post2}"#);
    let import = import_member(
        checker,
        "sklearn.model_selection",
        "cross_validate",
        a.start(),
    )?;
    Some(Fix::unsafe_edits(
        Edit::range_replacement(combined, a.range()),
        import.chain([Edit::range_replacement(results, b.range())]),
    ))
}
