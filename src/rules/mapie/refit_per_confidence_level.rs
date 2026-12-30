use crate::checker::Checker;
use crate::edits::own_line_indentation;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::keyword_value;

use super::member;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Stmt, helpers::any_over_expr};
use ruff_python_semantic::BindingKind;

use ruff_text_size::{Ranged, TextLen, TextRange};

pub static RULE: RuleMeta = RuleMeta {
    id: "mapie/refit-per-confidence-level",
    name: "refit-per-confidence-level",
    pack: Pack::Mapie,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Fit a single conformal model for all confidence levels.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Some(Expr::Name(level)) = keyword_value(call, "confidence_level") else {
        return;
    };
    let semantic = checker.semantic();
    let Some(id) = semantic.resolve_name(level) else {
        return;
    };
    let binding = semantic.binding(id);
    if !matches!(binding.kind, BindingKind::LoopVar)
        || !matches!(
            member(checker, &call.func),
            Some(
                "SplitConformalRegressor"
                    | "SplitConformalClassifier"
                    | "CrossConformalRegressor"
                    | "CrossConformalClassifier"
                    | "JackknifeAfterBootstrapRegressor"
                    | "CrossConformalizedQuantileRegressor"
            )
        )
    {
        return;
    }
    let target = binding.range();
    let in_comprehension = semantic.current_expressions().any(|e| {
        let generators: &[ruff_python_ast::Comprehension] = match e {
            Expr::ListComp(c) => &c.generators,
            Expr::DictComp(c) => &c.generators,
            Expr::Generator(c) => &c.generators,
            _ => return false,
        };
        generators
            .iter()
            .any(|g| g.target.range().contains_range(target))
    });
    let enclosing = semantic
        .current_statements()
        .find(|stmt| matches!(stmt,Stmt::For(f) if f.target.range().contains_range(target)));
    if !in_comprehension && enclosing.is_none() {
        return;
    }
    let fix = enclosing.and_then(|stmt| batch(checker, stmt, call, level.range()));
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        format!(
            "This fits a model per value of {}. Pass all confidence levels together and fit once.",
            level.id
        ),
        fix,
    );
}

// Rewrite only a literal loop with a single fit and a per-level result assignment.
// Keep the result container and the order in which it is populated.
fn batch(checker: &Checker<'_>, stmt: &Stmt, call: &ExprCall, level: TextRange) -> Option<Fix> {
    let f = stmt.as_for_stmt()?;
    let name = f.target.as_name_expr()?.id.as_str();
    let [make, fit, store] = &*f.body else {
        return None;
    };
    let assign = make.as_assign_stmt()?;
    let [Expr::Name(model)] = &*assign.targets else {
        return None;
    };
    if f.is_async
        || !f.orelse.is_empty()
        || assign.value.range() != call.range()
        || ["levels", "level_index", "y_pis"]
            .iter()
            .any(|s| checker.semantic().lookup_symbol(s).is_bound())
    {
        return None;
    }
    let values = match &*f.iter {
        Expr::Tuple(t) => &t.elts,
        Expr::List(l) => &l.elts,
        _ => return None,
    };
    if values.is_empty() || !values.iter().all(Expr::is_number_literal_expr) {
        return None;
    }
    let training = fit.as_expr_stmt()?.value.as_call_expr()?;
    let method = training.func.as_attribute_expr()?;
    if !matches!(method.attr.as_str(), "fit" | "fit_conformalize")
        || checker.slice(&*method.value) != model.id.as_str()
    {
        return None;
    }
    let result = store.as_assign_stmt()?;
    let [Expr::Subscript(slot)] = &*result.targets else {
        return None;
    };
    if !slot.value.is_name_expr() || checker.slice(&*slot.slice) != name {
        return None;
    }
    let prediction = intervals(checker, &result.value, model.id.as_str())?;
    let depends =
        |e: &Expr| e.range() != level && e.as_name_expr().is_some_and(|n| n.id.as_str() == name);
    if any_over_expr(&assign.value, depends)
        || any_over_expr(&fit.as_expr_stmt()?.value, depends)
        || any_over_expr(&result.value, depends)
    {
        return None;
    }
    let indent = own_line_indentation(checker, stmt)?;
    let inner = own_line_indentation(checker, store)?;
    let fit_indent = own_line_indentation(checker, fit)?;
    let header = TextRange::new(stmt.start(), make.start());
    if checker.indexer().comment_ranges().intersects(header)
        || checker
            .indexer()
            .comment_ranges()
            .intersects(result.range())
    {
        return None;
    }
    let nl = checker.stylist().line_ending().as_str();
    let levels = values
        .iter()
        .map(|value| checker.slice(value))
        .collect::<Vec<_>>()
        .join(", ");
    let dedent =
        |s: &Stmt| Edit::deletion(s.start() - inner.text_len() + indent.text_len(), s.start());
    if fit_indent != inner || inner == indent || !inner.starts_with(indent) {
        return None;
    }
    let output = format!(
        "y_pis = {prediction}{nl}{indent}for level_index, {name} in enumerate(levels):{nl}{inner}{} = y_pis[:, :, level_index]",
        checker.slice(slot)
    );
    Some(Fix::unsafe_edits(
        Edit::range_replacement(format!("levels = [{levels}]{nl}{indent}"), header),
        [
            Edit::range_replacement("levels".to_owned(), level),
            dedent(fit),
            dedent(store),
            Edit::range_replacement(output, result.range()),
        ],
    ))
}

fn intervals<'a>(checker: &Checker<'a>, value: &Expr, model: &str) -> Option<&'a str> {
    let selected = value.as_subscript_expr()?;
    let [Expr::Slice(a), Expr::Slice(b), last] = &*selected.slice.as_tuple_expr()?.elts else {
        return None;
    };
    let intervals = selected.value.as_subscript_expr()?;
    let predict = intervals.value.as_call_expr()?.func.as_attribute_expr()?;
    (checker.slice(a) == ":"
        && checker.slice(b) == ":"
        && checker.slice(last) == "0"
        && checker.slice(&*intervals.slice) == "1"
        && predict.attr.as_str() == "predict_interval"
        && checker.slice(&*predict.value) == model)
        .then(|| checker.slice(intervals))
}
