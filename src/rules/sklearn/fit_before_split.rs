use super::{
    following, member, single_use, supervised_step, supervised_transform, target_name,
    under_sampler,
};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::own_line_indentation;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    Expr, ExprCall, Stmt, StmtAssign,
    comparable::ComparableExpr,
    helpers::{any_over_body, any_over_expr},
};
use ruff_text_size::{Ranged, TextRange};
use std::fmt::Write;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/fit-before-split",
    name: "fit-before-split",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Split rows before learning from labels or resampling.",
};

const SAMPLE: &str = "Resampling before the split puts copies or neighbours of test rows in training. Split first and resample only the training rows.";
const TRANSFORM: &str = "The transformer learned from the test labels. Split first, fit on training rows and transform both parts.";

fn split(checker: &Checker<'_>, call: &ExprCall) -> bool {
    member(checker, &call.func, "model_selection") == Some("train_test_split")
}

fn has_split(checker: &Checker<'_>, var: Option<&str>) -> bool {
    any_over_body(following(checker), |expr| {
        let Expr::Call(c) = expr else { return false };
        var.is_none_or(|name| {
            c.arguments
                .args
                .iter()
                .any(|e| matches!(e,Expr::Name(n) if n.id==name))
        }) && split(checker, c)
    })
}

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if let Some(replace) = call.arguments.find_keyword("replace")
        && matches!(replace.value,Expr::BooleanLiteral(ref b) if b.value)
        && member(checker, &call.func, "utils") == Some("resample")
        && has_split(checker, None)
    {
        checker.report(&RULE, call.range(), SAMPLE);
        return;
    }
    let Expr::Attribute(method) = &*call.func else {
        return;
    };
    let step = &*method.value;
    let kind = method.attr.as_str();
    if kind == "transform" && step.is_subscript_expr() {
        grouped_mean(checker, call, step);
        return;
    }
    let Stmt::Assign(a) = checker.semantic().current_statement() else {
        return;
    };
    if kind == "corr" && call.arguments.is_empty() {
        correlation(checker, a, step);
        return;
    }
    let [target] = a.targets.as_slice() else {
        return;
    };
    if a.value.range() != call.range() {
        return;
    }
    let (var, fit, receiver) = match kind {
        "fit_transform" if supervised_transform(checker, step, call) => {
            let base = match target {
                Expr::Subscript(s) => &*s.value,
                _ => target,
            };
            let Expr::Name(n) = base else { return };
            if target_name(&n.id) {
                return;
            }
            (n, call, step)
        }
        "fit_resample" if !under_sampler(checker, step) => {
            let Expr::Tuple(pair) = target else { return };
            let [Expr::Name(n), _] = pair.elts.as_slice() else {
                return;
            };
            (n, call, step)
        }
        "transform" => {
            let (Expr::Name(n), Expr::Call(fit)) = (target, step) else {
                return;
            };
            let Expr::Attribute(m) = &*fit.func else {
                return;
            };
            let [x, _] = &*fit.arguments.args else { return };
            let [arg] = &*call.arguments.args else { return };
            if m.attr.as_str() != "fit"
                || !supervised_step(checker, &m.value)
                || !fit.arguments.keywords.is_empty()
                || !call.arguments.keywords.is_empty()
                || ComparableExpr::from(arg) != ComparableExpr::from(x)
            {
                return;
            }
            (n, fit, &*m.value)
        }
        _ => return,
    };
    if has_split(checker, Some(&var.id)) {
        let message = if kind == "fit_resample" {
            SAMPLE
        } else {
            TRANSFORM
        };
        let fix = move_fit(checker, target, fit, receiver);
        checker.report_full(&RULE, RULE.severity, a.range(), message, fix);
    }
}

fn target_used(checker: &Checker<'_>, frame: &Expr, column: &Expr) -> bool {
    if !column.is_string_literal_expr() {
        return false;
    }
    let target = |e: &Expr| {
        let Expr::Subscript(s) = e else { return false };
        ComparableExpr::from(&*s.value) == ComparableExpr::from(frame)
            && ComparableExpr::from(&*s.slice) == ComparableExpr::from(column)
    };
    let later = following(checker);
    let assigned = later.iter().any(|stmt| {
        matches!(stmt,Stmt::Assign(a) if target(&a.value)
        || matches!(&*a.value,Expr::Attribute(m) if m.attr.as_str()=="values" && target(&m.value)))
    });
    any_over_body(
        later,
        |expr| matches!(expr,Expr::Call(c) if (assigned || c.arguments.args.iter().any(target)) && split(checker,c)),
    )
}

fn grouped_mean(checker: &mut Checker<'_>, call: &ExprCall, step: &Expr) {
    let Expr::Subscript(sub) = step else { return };
    let Expr::Call(group) = &*sub.value else {
        return;
    };
    let Expr::Attribute(groupby) = &*group.func else {
        return;
    };
    if groupby.attr.as_str() == "groupby"
        && matches!(&*call.arguments.args,[Expr::StringLiteral(s)] if s.value.to_str()=="mean")
        && call.arguments.keywords.is_empty()
        && target_used(checker, &groupby.value, &sub.slice)
    {
        checker.report(&RULE,call.range(),"Each group mean includes test labels. Compute target means on the training rows after splitting.");
    }
}

fn correlation(checker: &mut Checker<'_>, a: &StmtAssign, frame: &Expr) {
    let Some(Expr::Subscript(sub)) = checker.semantic().current_expression_parent() else {
        return;
    };
    let select = any_over_expr(&a.value, |e| match e {
        Expr::Attribute(m) => matches!(
            m.attr.as_str(),
            "nlargest" | "nsmallest" | "head" | "tail" | "index"
        ),
        Expr::Compare(c) => c.ops.iter().any(|op| {
            matches!(
                op,
                ruff_python_ast::CmpOp::Gt
                    | ruff_python_ast::CmpOp::GtE
                    | ruff_python_ast::CmpOp::Lt
                    | ruff_python_ast::CmpOp::LtE
            )
        }),
        _ => false,
    });
    if select
        && !any_over_expr(
            &a.value,
            |e| matches!(e,Expr::Attribute(m) if m.attr.as_str()=="plot"),
        )
        && target_used(checker, frame, &sub.slice)
        && any_over_body(
            following(checker),
            |e| matches!(e,Expr::Subscript(s) if s.slice.is_name_expr() && ComparableExpr::from(&*s.value)==ComparableExpr::from(frame)),
        )
    {
        checker.report(&RULE,a.range(),"Test labels influenced feature selection. Compute correlations only on training rows or use SelectKBest in a pipeline.");
    }
}

fn move_fit(checker: &Checker<'_>, target: &Expr, fit: &ExprCall, step: &Expr) -> Option<Fix> {
    let stmt = checker.semantic().current_statement();
    let next = following(checker).first()?;
    let Stmt::Assign(a) = next else { return None };
    let split_call = a.value.as_call_expr()?;
    let [Expr::Tuple(out)] = a.targets.as_slice() else {
        return None;
    };
    let [train, test, labels, _] = out.elts.as_slice() else {
        return None;
    };
    let [features, actual] = &*split_call.arguments.args else {
        return None;
    };
    let [x, y] = &*fit.arguments.args else {
        return None;
    };
    if !out.elts.iter().all(Expr::is_name_expr)
        || !split(checker, split_call)
        || !x.is_name_expr()
        || !y.is_name_expr()
        || !fit.arguments.keywords.is_empty()
    {
        return None;
    }
    let indent = own_line_indentation(checker, stmt)?;
    let removal = TextRange::new(stmt.start(), next.start());
    if own_line_indentation(checker, next)? != indent
        || checker.indexer().comment_ranges().intersects(stmt.range())
        || checker
            .indexer()
            .in_multi_statement_line(stmt, checker.source())
        || checker
            .indexer()
            .in_multi_statement_line(next, checker.source())
    {
        return None;
    }
    // Leave trailing and intervening comments on their own lines.
    let removal = if checker.indexer().comment_ranges().intersects(removal) {
        stmt.range()
    } else {
        removal
    };
    let mut edits = vec![Edit::range_replacement(
        checker.slice(x).into(),
        features.range(),
    )];
    let (train, test, labels) = (
        checker.slice(train),
        checker.slice(test),
        checker.slice(labels),
    );
    let nl = checker.stylist().line_ending().as_str();
    let mut post = format!("{nl}{indent}");
    let step_text = checker.slice(step);
    match target {
        Expr::Name(n)
            if checker.slice(features) == n.id.as_str()
                && checker.slice(actual) == checker.slice(y)
                && (checker.slice(x) == n.id.as_str() || single_use(checker, &n.id)) =>
        {
            let name = if step.is_call_expr() && checker.semantic().is_available("transformer") {
                write!(post, "transformer = {step_text}{nl}{indent}").ok()?;
                "transformer"
            } else if step.is_name_expr() || step.is_attribute_expr() {
                step_text
            } else {
                return None;
            };
            write!(post,"{train} = {name}.fit_transform({train}, {labels}){nl}{indent}{test} = {name}.transform({test})").ok()?;
        }
        Expr::Tuple(pair) => {
            let [Expr::Name(more), Expr::Name(extra)] = pair.elts.as_slice() else {
                return None;
            };
            if !matches!(step, Expr::Call(_) | Expr::Attribute(_) | Expr::Name(_))
                || checker.slice(features) != more.id.as_str()
                || checker.slice(actual) != extra.id.as_str()
                || !single_use(checker, &more.id)
                || !single_use(checker, &extra.id)
            {
                return None;
            }
            edits.push(Edit::range_replacement(
                checker.slice(y).into(),
                actual.range(),
            ));
            write!(
                post,
                "{train}, {labels} = {step_text}.fit_resample({train}, {labels})"
            )
            .ok()?;
        }
        _ => return None,
    }
    edits.push(Edit::insertion(post, next.end()));
    Some(Fix::unsafe_edits(Edit::range_deletion(removal), edits))
}
