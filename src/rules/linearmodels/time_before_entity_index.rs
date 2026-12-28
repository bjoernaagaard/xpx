use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::{any_over_expr, is_const_true};
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::{is_option, keyword_value};
use crate::rules::linearmodels::{Callee, callee};
use crate::rules::pandas::has_comment;

pub static RULE: RuleMeta = RuleMeta {
    id: "linearmodels/time-before-entity-index",
    name: "time-before-entity-index",
    pack: Pack::Linearmodels,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Put the entity before the time in the index of a panel.",
};

const TIME_NAMES: &[&str] = &[
    "year",
    "years",
    "yr",
    "fyear",
    "date",
    "dates",
    "datadate",
    "time",
    "month",
    "quarter",
    "qtr",
    "period",
    "periods",
    "week",
    "day",
    "hour",
    "minute",
    "datetime",
    "timestamp",
    "yearmonth",
    "year_month",
    "yyyymm",
    "ym",
    "wave",
    "season",
    "t",
];

/// The models that read the index as the entity and the time.
const INDEXED_MODELS: &[&str] = &[
    "PanelOLS",
    "PooledOLS",
    "RandomEffects",
    "BetweenOLS",
    "FirstDifferenceOLS",
    "FamaMacBeth",
];

/// The methods and functions that can give a frame another index.
const INDEX_METHODS: &[&str] = &[
    "set_index",
    "reset_index",
    "swaplevel",
    "reorder_levels",
    "stack",
    "unstack",
    "pivot",
    "pivot_table",
    "melt",
    "groupby",
    "merge",
    "join",
    "concat",
    "from_arrays",
    "from_tuples",
    "from_frame",
    "from_product",
];

/// Check `<frame>.set_index([<time>, <entity>])`.
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !matches!(call.func.as_ref(), Expr::Attribute(func) if func.attr.as_str() == "set_index") {
        return;
    }
    let Some(Expr::List(names)) = call.arguments.args.first() else {
        return;
    };
    let [time, entity] = names.elts.as_slice() else {
        return;
    };
    if !is_option(time, TIME_NAMES)
        || !entity.is_string_literal_expr()
        || is_option(entity, TIME_NAMES)
        || !checker.is_rule_enabled(&RULE)
        || is_index_changed_in_chain(checker, call)
        || !reaches_panel_model(checker, call)
    {
        return;
    }
    let (time_source, entity_source) = (checker.slice(time), checker.slice(entity));
    let message = format!(
        "The linearmodels panel models read the first level of the index as the entity and the second as the time, and {time_source} is named like a time. With year first, PanelOLS read the wage panel as 8 entities over 545 periods, and entity_effects=True gave married 0.1622, the estimate with year effects, where the worker effects give 0.2483. Put the entity first, as in [{entity_source}, {time_source}]."
    );
    let fix = (!has_comment(checker, names.range())).then(|| {
        Fix::unsafe_edits(
            Edit::range_replacement(entity_source.to_string(), time.range()),
            [Edit::range_replacement(
                time_source.to_string(),
                entity.range(),
            )],
        )
    });
    checker.report_full(&RULE, RULE.severity, names.range(), message, fix);
}

/// Returns `true` for a chain that goes on with another index, as in
/// `<frame>.set_index(...).swaplevel()`.
fn is_index_changed_in_chain(checker: &Checker<'_>, set_index: &ExprCall) -> bool {
    checker
        .semantic()
        .current_expressions()
        .skip(1)
        .take_while(|expr| !is_argument_of(set_index.range(), expr))
        .any(
            |expr| matches!(expr, Expr::Attribute(method) if is_index_method(method.attr.as_str())),
        )
}

fn is_index_method(name: &str) -> bool {
    INDEX_METHODS.contains(&name)
}

/// Returns `true` if `expr` is a call with `range` in its arguments.
fn is_argument_of(range: TextRange, expr: &Expr) -> bool {
    matches!(expr, Expr::Call(call) if call.arguments.range().contains_range(range))
}

/// Returns `true` if `expr` builds a panel model with `range` in its arguments.
fn is_argument_of_panel_model<'a>(checker: &Checker<'a>, range: TextRange, expr: &'a Expr) -> bool {
    is_argument_of(range, expr)
        && matches!(expr, Expr::Call(call)
        if matches!(
            callee(checker, call),
            Some(Callee::Function(class) | Callee::Builder { class, .. })
                if INDEXED_MODELS.contains(&class)
        ))
}

/// Returns `true` if the indexed frame is an argument of a panel model, or goes there by name.
fn reaches_panel_model(checker: &Checker<'_>, set_index: &ExprCall) -> bool {
    let semantic = checker.semantic();
    if semantic
        .current_expressions()
        .any(|expr| is_argument_of_panel_model(checker, set_index.range(), expr))
    {
        return true;
    }
    let is_assigned_frame = |target: &Expr| {
        matches!(target, Expr::Name(frame)
            if !is_assigned_after(checker, &frame.id, set_index)
                && is_read_by_panel_model(checker, &frame.id, set_index))
    };
    let is_assigned = match semantic.current_statement() {
        Stmt::Assign(assign) => assign.targets.iter().any(is_assigned_frame),
        Stmt::AnnAssign(assign) => is_assigned_frame(&assign.target),
        _ => false,
    };
    is_assigned
        || inplace_frame(set_index).is_some_and(|frame| {
            !is_assigned_after(checker, frame, set_index)
                && is_read_by_panel_model(checker, frame, set_index)
        })
}

/// The name of the frame in `<frame>.<method>(..., inplace=True)`.
fn inplace_frame(call: &ExprCall) -> Option<&str> {
    let frame = call.func.as_attribute_expr()?.value.as_name_expr()?;
    keyword_value(call, "inplace")
        .is_some_and(is_const_true)
        .then_some(frame.id.as_str())
}

/// Returns `true` if a later statement gives `name` another value.
fn is_assigned_after(checker: &Checker<'_>, name: &str, set_index: &ExprCall) -> bool {
    let semantic = checker.semantic();
    semantic
        .current_scopes()
        .find(|scope| scope.has(name))
        .is_some_and(|scope| {
            scope
                .get_all(name)
                .any(|id| semantic.binding(id).start() > set_index.end())
        })
}

/// Returns `true` if a panel model reads the frame `name`, and nothing but `set_index` can give
/// that frame its index.
fn is_read_by_panel_model(checker: &Checker<'_>, name: &str, set_index: &ExprCall) -> bool {
    let semantic = checker.semantic();
    let Some(scope) = semantic.current_scopes().find(|scope| scope.has(name)) else {
        return false;
    };
    let is_other_index = |expr: &Expr| {
        matches!(expr, Expr::Call(call)
            if matches!(call.func.as_ref(), Expr::Attribute(func)
                if is_index_method(func.attr.as_str()))
                && !set_index.range().contains_range(call.range())
                && checker.slice(call) != checker.slice(set_index))
    };
    let mut is_read = false;
    for binding in scope.get_all(name).map(|id| semantic.binding(id)) {
        let value = binding
            .statement(semantic)
            .and_then(|statement| match statement {
                Stmt::Assign(assign) => Some(assign.value.as_ref()),
                Stmt::AnnAssign(assign) => assign.value.as_deref(),
                _ => None,
            });
        if value.is_some_and(|value| any_over_expr(value, is_other_index)) {
            return false;
        }
        for reference in binding.references().map(|id| semantic.reference(id)) {
            let Some(node) = reference.expression_id() else {
                continue;
            };
            let sets_index = semantic
                .expressions(node)
                .skip(1)
                .take(2)
                .any(|expr| match expr {
                    Expr::Attribute(attribute) => {
                        attribute.attr.as_str() == "index" && attribute.ctx.is_store()
                    }
                    Expr::Call(call) => inplace_frame(call) == Some(name) && is_other_index(expr),
                    _ => false,
                });
            if sets_index {
                return false;
            }
            is_read |= reference.start() > set_index.end()
                && semantic
                    .expressions(node)
                    .any(|expr| is_argument_of_panel_model(checker, reference.range(), expr));
        }
    }
    is_read
}
