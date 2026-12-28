use super::{called, has_call, member, method, same};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::own_line_indentation;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Number, Stmt, StmtAssign, helpers::any_over_body};
use ruff_text_size::{Ranged, TextRange};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/refit-per-n-estimators",
    name: "refit-per-n-estimators",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Grow one warm-start ensemble across increasing tree counts.",
};

pub fn check(checker: &mut Checker<'_>, assignment: &StmtAssign) {
    let ([model], Expr::Call(rhs)) = (assignment.targets.as_slice(), &*assignment.value) else {
        return;
    };
    let ctor = match &*rhs.func {
        Expr::Attribute(m) if m.attr.as_str() == "fit" => {
            let Expr::Call(c) = &*m.value else { return };
            c
        }
        _ => rhs,
    };
    let Some(count) = ctor.arguments.find_keyword("n_estimators") else {
        return;
    };
    let Some(anchor) = checker
        .semantic()
        .current_statements()
        .take_while(|s| !matches!(s, Stmt::FunctionDef(_) | Stmt::ClassDef(_)))
        .find(|s| s.is_for_stmt())
    else {
        return;
    };
    let Stmt::For(f) = anchor else { return };
    if !same(&f.target, &count.value)
        || !f
            .body
            .iter()
            .any(|s| s.range().contains_range(assignment.range()))
        || !matches!(
            member(checker, &ctor.func, "ensemble"),
            Some(
                "RandomForestClassifier"
                    | "RandomForestRegressor"
                    | "ExtraTreesClassifier"
                    | "ExtraTreesRegressor"
                    | "GradientBoostingClassifier"
                    | "GradientBoostingRegressor"
                    | "BaggingClassifier"
                    | "BaggingRegressor"
                    | "IsolationForest"
            )
        )
        || f.body
            .iter()
            .any(|s| matches!(s, Stmt::For(_) | Stmt::While(_)))
    {
        return;
    }
    if method(rhs) != Some("fit")
        && !has_call(&f.body, |c| {
            c.start() > assignment.end()
                && matches!(&*c.func, Expr::Attribute(m) if m.attr.as_str() == "fit" && same(&m.value, model))
        })
    {
        return;
    }
    if has_call(&f.body, |c| excluded(checker, c, model)) {
        return;
    }
    let fix = warm_start(checker, anchor, assignment, model, ctor, rhs);
    let class = checker.slice(&*ctor.func);
    let n = checker.slice(&count.value);
    let message = format!(
        "This loop fits {class} from scratch. For increasing tree counts, construct it once with warm_start=True and call set_params(n_estimators={n}) before each fit."
    );
    checker.report_full(&RULE, RULE.severity, assignment.range(), message, fix);
}

fn excluded(checker: &Checker<'_>, call: &ExprCall, model: &Expr) -> bool {
    if matches!(
        called(call),
        Some(
            "time"
                | "time_ns"
                | "perf_counter"
                | "perf_counter_ns"
                | "process_time"
                | "monotonic"
                | "default_timer"
                | "timeit"
                | "now"
        )
    ) {
        return true;
    }
    call.arguments
        .find_positional(0)
        .is_some_and(|x| same(x, model))
        && (matches!(
            called(call),
            Some(
                "cross_val_score"
                    | "cross_validate"
                    | "cross_val_predict"
                    | "GridSearchCV"
                    | "RandomizedSearchCV"
                    | "learning_curve"
                    | "validation_curve"
                    | "clone"
            )
        ) || super::cv_function(checker, call)
            || super::search(checker, call)
            || member(checker, &call.func, "base") == Some("clone"))
}

fn warm_start(
    checker: &Checker<'_>,
    anchor: &Stmt,
    assignment: &StmtAssign,
    model: &Expr,
    ctor: &ExprCall,
    rhs: &ExprCall,
) -> Option<Fix> {
    let f = anchor.as_for_stmt()?;
    let name = &model.as_name_expr()?.id;
    let n = &f.target.as_name_expr()?.id;
    let count = ctor.arguments.find_keyword("n_estimators")?;
    if f.body.first()?.range() != assignment.range()
        || name == n
        || !increasing(&f.iter)
        || !ctor.arguments.args.is_empty()
        || ctor
            .arguments
            .keywords
            .iter()
            .any(|k| match k.arg.as_deref() {
                None | Some("warm_start") => true,
                Some("n_estimators") => false,
                _ => !k.value.is_literal_expr(),
            })
        || checker
            .indexer()
            .comment_ranges()
            .intersects(assignment.range())
        || any_over_body(
            &f.body,
            |e| matches!(e, Expr::Name(v) if v.id == *name && v.ctx.is_store() && v.range() != model.range()),
        )
    {
        return None;
    }
    let indent = own_line_indentation(checker, anchor)?;
    let newline = checker.stylist().line_ending().as_str();
    let before = checker.slice(TextRange::new(ctor.start(), count.start()));
    let after = checker.slice(TextRange::new(count.end(), ctor.end()));
    let build = format!("{name} = {before}warm_start=True{after}{newline}{indent}");
    let mut update = format!("{name}.set_params(n_estimators={n})");
    if method(rhs) == Some("fit") {
        update.push_str(".fit");
        update.push_str(checker.slice(&rhs.arguments));
    }
    Some(Fix::unsafe_edits(
        Edit::insertion(build, anchor.start()),
        [Edit::range_replacement(update, assignment.range())],
    ))
}

fn increasing(iter: &Expr) -> bool {
    let counts = match iter {
        Expr::List(l) => &l.elts,
        Expr::Tuple(t) => &t.elts,
        _ => return false,
    };
    let mut previous = 0;
    counts.len() > 1
        && counts.iter().all(|e| {
            let Expr::NumberLiteral(literal) = e else {
                return false;
            };
            let Number::Int(i) = &literal.value else {
                return false;
            };
            let Some(n) = i.as_u64() else { return false };
            let grows = n > previous;
            previous = n;
            grows
        })
}
