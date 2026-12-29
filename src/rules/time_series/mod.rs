mod gap_unsafe_lag;
mod mape_on_intermittent;
mod missing_future_exog;
mod random_time_split;
mod ungrouped_lag;

use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ModModule, Stmt};

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

use super::arch::{int_value, keyword_value};
use super::feature_engineering::{fresh_binding, fresh_value, local_binding, resolved};
use super::pandas::{lists_every_argument, method_call};
use super::polars::polars_row_lag_on_time_series::{is_lag_method, is_rolling_method};
use ruff_text_size::Ranged;

pub(super) const EVALUATE: &[&str] = &["utilsforecast", "evaluation", "evaluate"];

pub const RULES: &[&RuleMeta] = &[
    &gap_unsafe_lag::RULE,
    &mape_on_intermittent::RULE,
    &missing_future_exog::RULE,
    &random_time_split::RULE,
    &ungrouped_lag::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !lists_every_argument(&call.arguments) {
        return;
    }
    if checker.is_rule_enabled(&random_time_split::RULE) {
        random_time_split::check(checker, call);
    }
    if checker.is_rule_enabled(&mape_on_intermittent::RULE) {
        mape_on_intermittent::check(checker, call);
    }
    let Some(method) = call.func.as_attribute_expr() else {
        return;
    };
    let name = method.attr.as_str();
    if matches!(name, "predict" | "forecast") && checker.is_rule_enabled(&missing_future_exog::RULE)
    {
        missing_future_exog::check(checker, call, &method.value);
    }
    let lag = checker.is_rule_enabled(&ungrouped_lag::RULE);
    let gap = checker.is_rule_enabled(&gap_unsafe_lag::RULE);
    if lag && name == "fit" {
        ungrouped_lag::forecast(checker, call, &method.value);
    }
    if !(lag || gap)
        || !(is_lag_method(name)
            || is_rolling_method(name)
            || matches!(name, "rolling" | "ewm" | "transform"))
    {
        return;
    }
    let args = &call.arguments;
    if keyword_value(call, "axis").is_some()
        || (name == "transform" && args.find_argument_value("axis", 1).is_some())
        || (name == "rolling"
            && args
                .find_argument_value("window", 0)
                .is_none_or(|v| int_value(v).is_none() && !v.is_string_literal_expr()))
        || (is_lag_method(name)
            && (args.args.len() > 1
                || args
                    .find_argument_value("periods", 0)
                    .or_else(|| keyword_value(call, "n"))
                    .is_some_and(|v| int_value(v).is_none_or(|n| n == 0))))
    {
        return;
    }
    let Some((frame, grouped)) = lag_frame(checker, &method.value) else {
        return;
    };
    if (frame.polars && matches!(name, "pct_change" | "ewm" | "rolling" | "transform"))
        || (!frame.polars && is_rolling_method(name))
    {
        return;
    }
    if lag
        && !grouped
        && matches!(name, "shift" | "diff" | "rolling" | "transform")
        && frame.panel()
    {
        ungrouped_lag::check(checker, call);
    }
    if gap && name != "transform" {
        gap_unsafe_lag::check(checker, call, name, &frame);
    }
}

// Read only literal frame schemas. A user-defined object with a shift, predict or
// sample method supplies no evidence about time order, panel keys or actuals.
struct Frame<'a> {
    data: &'a ruff_python_ast::ExprDict,
    polars: bool,
    times: &'a [Expr],
    ids: Option<&'a [Expr]>,
    actuals: Option<&'a [Expr]>,
    extra: bool,
    sorted: Option<Order>,
    time_column: &'a str,
}

impl Frame<'_> {
    fn panel(&self) -> bool {
        self.ids.is_some_and(|ids| {
            ids.windows(2).any(|w| {
                ruff_python_ast::comparable::ComparableExpr::from(&w[0])
                    != ruff_python_ast::comparable::ComparableExpr::from(&w[1])
            })
        })
    }
}

fn string(expr: &Expr) -> Option<&str> {
    Some(expr.as_string_literal_expr()?.value.to_str())
}

fn split(checker: &Checker<'_>, call: &ExprCall) -> bool {
    resolved(
        checker,
        &call.func,
        &["sklearn", "model_selection", "train_test_split"],
    ) && lists_every_argument(&call.arguments)
}

fn lag_frame<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<(Frame<'a>, bool)> {
    let (source, column, polars_expr) = if let Expr::Subscript(sub) = expr {
        (&*sub.value, Some(string(&sub.slice)?), false)
    } else if let Some(col) = expr.as_call_expr()
        && resolved(checker, &col.func, &["polars", "col"])
    {
        let [column] = col.arguments.args.as_ref() else {
            return None;
        };
        let outer = checker.semantic().current_expression_parent()?;
        let (method, args) = method_call(outer)?;
        if !matches!(method.attr.as_str(), "select" | "with_columns") || !lists_every_argument(args)
        {
            return None;
        }
        (&*method.value, Some(string(column)?), true)
    } else {
        (expr, None, false)
    };
    let (source, grouped) = if let Some((group, args)) = method_call(source)
        && group.attr.as_str() == "groupby"
    {
        if args.len() != 1 || string(args.find_argument_value("by", 0)?)? != "unique_id" {
            return None;
        }
        (&*group.value, true)
    } else {
        (source, false)
    };
    let frame = partition(checker, source, None)?;
    if column == Some("unique_id")
        || (polars_expr && !frame.polars)
        || (grouped && (frame.polars || frame.ids.is_none()))
        || column.is_some_and(|col| {
            !frame
                .data
                .iter_keys()
                .flatten()
                .any(|key| string(key) == Some(col))
        })
    {
        return None;
    }
    Some((frame, grouped))
}

fn split_input<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<(&'a ExprCall, usize)> {
    let binding = fresh_binding(checker, expr)?;
    let assignment = binding.statement(checker.semantic())?.as_assign_stmt()?;
    let [Expr::Tuple(pair)] = assignment.targets.as_slice() else {
        return None;
    };
    let call = assignment.value.as_call_expr()?;
    let index = pair
        .elts
        .iter()
        .position(|e| e.range() == binding.range())?;
    (pair.elts.len() == 2 && call.arguments.args.len() == 1 && split(checker, call))
        .then_some((call, index))
}

// Fit expects training rows (0), metrics expect test rows (1), and lags accept either.
fn partition<'a>(checker: &Checker<'a>, expr: &'a Expr, side: Option<usize>) -> Option<Frame<'a>> {
    let Some((call, index)) = split_input(checker, expr) else {
        return frame(checker, expr);
    };
    if side.is_some_and(|i| i != index) {
        return None;
    }
    let mut data = frame(checker, call.arguments.args.first()?)?;
    let cut = training_len(call, data.times.len()).filter(|_| data.sorted.is_none());
    // Retain schema evidence even when we cannot identify the rows.
    let rows = |values: &'a [Expr]| match cut {
        Some(n) if index == 0 => &values[..n],
        Some(n) => &values[n..],
        None => &[],
    };
    data.ids = data.ids.map(rows);
    data.actuals = data.actuals.map(rows);
    data.times = rows(data.times);
    Some(data)
}

// Only a known chronological split provides evidence about individual rows.
fn training_len(call: &ExprCall, rows: usize) -> Option<usize> {
    if !matches!(keyword_value(call, "shuffle")?, Expr::BooleanLiteral(b) if !b.value)
        || keyword_value(call, "train_size").is_some()
        || keyword_value(call, "stratify").is_some()
    {
        return None;
    }
    let n = match keyword_value(call, "test_size") {
        None => rows.div_ceil(4),
        Some(size) => usize::try_from(int_value(size)?).ok()?,
    };
    (0 < n && n < rows).then(|| rows - n)
}

fn frame<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<Frame<'a>> {
    let (expr, sorted) = unsort(expr)?;
    let source = if expr.is_name_expr() {
        let binding = local_binding(checker, expr)?;
        let sem = checker.semantic();
        if !matches!(
            sem.parent_statement(binding.source?),
            None | Some(Stmt::FunctionDef(_))
        ) {
            return None;
        }
        for id in binding.references() {
            let r = sem.reference(id);
            // The assignment target is written after its right-hand side.
            if r.start() >= expr.start()
                || matches!(sem.current_statement(), Stmt::Assign(a)
                if a.value.range().contains_range(expr.range()) && a.targets.iter().any(|t| t.range().contains_range(r.range())))
            {
                continue;
            }
            let parent = sem.expressions(r.expression_id()?).nth(1)?;
            if !parent.as_call_expr().is_some_and(|c| {
                split(checker, c)
                    && c.arguments
                        .args
                        .first()
                        .is_some_and(|a| a.range() == r.range())
            }) {
                return None;
            }
        }
        super::cvxpy::unique_local_rhs(checker, expr)?
    } else {
        expr
    };
    let (source, pre_sorted) = unsort(source)?;
    let ctor = source.as_call_expr()?;
    let polars = resolved(checker, &ctor.func, &["polars", "DataFrame"]);
    if (!polars && !resolved(checker, &ctor.func, &["pandas", "DataFrame"]))
        || ctor.arguments.len() != 1
    {
        return None;
    }
    let data = ctor
        .arguments
        .find_argument_value("data", 0)?
        .as_dict_expr()?;
    let (mut times, mut ids, mut actuals) = (None, None, None);
    let mut extra = false;
    let mut time_column = "";
    let mut len = None;
    for item in data {
        let values = item.value.as_list_expr()?.elts.as_slice();
        if values.is_empty()
            || !values.iter().all(Expr::is_literal_expr)
            || len.replace(values.len()).is_some_and(|n| n != values.len())
        {
            return None;
        }
        let slot = match string(item.key.as_ref()?)? {
            time @ ("ds" | "date" | "timestamp" | "time") => {
                time_column = time;
                &mut times
            }
            "unique_id" => &mut ids,
            "y" => &mut actuals,
            _ => {
                extra = true;
                continue;
            }
        };
        if slot.replace(values).is_some() {
            return None;
        }
    }
    Some(Frame {
        data,
        polars,
        times: times?,
        time_column,
        ids,
        actuals,
        extra,
        sorted: sorted.or(pre_sorted),
    })
}

#[derive(PartialEq, Eq)]
enum Order {
    Time,
    Panel,
}

fn unsort(expr: &Expr) -> Option<(&Expr, Option<Order>)> {
    if let Some((method, args)) = method_call(expr)
        && matches!(method.attr.as_str(), "sort_values" | "sort")
    {
        if args.len() != 1 {
            return None;
        }
        let by = args.find_argument_value("by", 0)?;
        if string(by) == Some("ds") {
            return Some((&method.value, Some(Order::Time)));
        }
        let [key, time] = by.as_list_expr()?.elts.as_slice() else {
            return None;
        };
        return (string(key) == Some("unique_id") && string(time) == Some("ds"))
            .then_some((&method.value, Some(Order::Panel)));
    }
    Some((expr, None))
}

fn default_columns(args: &ruff_python_ast::Arguments) -> bool {
    ["id_col", "time_col", "target_col"]
        .iter()
        .all(|key| args.find_keyword(key).is_none())
}

fn forecast_model<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a ExprCall> {
    let ctor = fresh_value(checker, expr)?.as_call_expr()?;
    (resolved(checker, &ctor.func, &["mlforecast", "MLForecast"])
        && lists_every_argument(&ctor.arguments))
    .then_some(ctor)
}
