mod all_caps_title;
mod animation_frame;
mod area_axis_without_zero;
mod axis_title_column_name;
mod bar_axis_without_zero;
mod box_plot_ink;
mod boxed_axis_frame;
mod default_template;
mod dual_y_axis;
mod explicit_grid;
mod free_facet_scales;
mod gauge_indicator;
mod heatmap_smoothing;
mod legend_instead_of_labels;
mod marker_size_diameter;
mod mercator_choropleth;
mod pandas_backend;
mod pattern_fill;
mod pie_chart;
mod polar_bar_area;
mod rainbow_colorscale;
mod redundant_color;
mod rotated_tick_labels;
mod spline_line;
mod sunburst_as_pie;
mod table_for_small_data;
mod three_d_for_two_d;

use ruff_diagnostics::Edit;
use ruff_python_ast::comparable::ComparableExpr;
use ruff_python_ast::name::QualifiedName;
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Arguments, Expr, ExprAttribute, ExprCall, ModModule, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, RuleMeta};

#[cfg(feature = "typed")]
pub(crate) use default_template::TemplateState;

#[cfg(feature = "typed")]
pub(super) fn check_typed_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if checker.is_rule_enabled(&default_template::RULE) {
        default_template::check(checker, call);
    }
    typed::check_call(checker, call);
}

#[cfg(feature = "typed")]
pub(super) fn check_typed_attribute(checker: &mut Checker<'_>, attr: &ExprAttribute) {
    if checker.is_rule_enabled(&default_template::RULE) {
        default_template::check_attribute(checker, attr);
    }
}

#[cfg(feature = "typed")]
pub(super) fn check_typed_stmt<'a>(checker: &mut Checker<'a>, stmt: &'a Stmt) {
    if checker.is_rule_enabled(&default_template::RULE) {
        default_template::check_stmt(checker, stmt);
    }
    if let Stmt::Assign(assign) = stmt {
        if checker.is_rule_enabled(&animation_frame::RULE) {
            animation_frame::check_assignment(checker, assign);
        }
        if checker.is_rule_enabled(&rainbow_colorscale::RULE) {
            rainbow_colorscale::check_assignment(checker, assign);
        }
    }
}

#[cfg(feature = "typed")]
pub(super) fn finish(checker: &mut Checker<'_>) {
    if checker.is_rule_enabled(&default_template::RULE) {
        default_template::finish(checker);
    }
}

pub const TYPED_RULES: &[&RuleMeta] = &[
    &all_caps_title::RULE,
    &animation_frame::RULE,
    &area_axis_without_zero::RULE,
    &bar_axis_without_zero::RULE,
    &boxed_axis_frame::RULE,
    &default_template::RULE,
    &dual_y_axis::RULE,
    &explicit_grid::RULE,
    &free_facet_scales::RULE,
    &heatmap_smoothing::RULE,
    &legend_instead_of_labels::RULE,
    &pie_chart::RULE,
    &rainbow_colorscale::RULE,
    &rotated_tick_labels::RULE,
    &spline_line::RULE,
];

pub const RULES: &[&RuleMeta] = &[
    &axis_title_column_name::RULE,
    &box_plot_ink::RULE,
    &gauge_indicator::RULE,
    &marker_size_diameter::RULE,
    &mercator_choropleth::RULE,
    &pattern_fill::RULE,
    &polar_bar_area::RULE,
    &redundant_color::RULE,
    &sunburst_as_pie::RULE,
    &table_for_small_data::RULE,
    &three_d_for_two_d::RULE,
];
pub const UNEXERCISED_FIX_REASONS: &[(&str, &str)] = &[];
pub const FIX_SAFETY_OVERRIDES: &[(&str, FixSafety, &str)] = &[];

/// A rule that reads one call of a plotly function or class.
type CallCheck = for<'a> fn(&mut Checker<'a>, &'a ExprCall, PlotlyCall<'a>);

const CALL_CHECKS: &[(&RuleMeta, CallCheck)] = &[
    (&axis_title_column_name::RULE, axis_title_column_name::check),
    (&box_plot_ink::RULE, box_plot_ink::check),
    (&gauge_indicator::RULE, gauge_indicator::check),
    (&marker_size_diameter::RULE, marker_size_diameter::check),
    (&mercator_choropleth::RULE, mercator_choropleth::check),
    (&pattern_fill::RULE, pattern_fill::check),
    (&polar_bar_area::RULE, polar_bar_area::check),
    (&redundant_color::RULE, redundant_color::check),
    (&sunburst_as_pie::RULE, sunburst_as_pie::check),
    (&table_for_small_data::RULE, table_for_small_data::check),
    (&three_d_for_two_d::RULE, three_d_for_two_d::check),
];

#[inline]
pub fn check_module<'a>(_checker: &mut Checker<'a>, _module: &'a ModModule) {}

#[inline]
pub fn check_stmt<'a>(_checker: &mut Checker<'a>, _stmt: &'a Stmt) {}

#[inline]
pub fn check_expr<'a>(_checker: &mut Checker<'a>, _expr: &'a Expr) {}

#[inline]
pub fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Expr::Attribute(callee) = &*call.func else {
        return;
    };
    if callee.attr.as_str() == "update_traces"
        && checker.is_rule_enabled(&marker_size_diameter::RULE)
    {
        marker_size_diameter::check_update(checker, call);
    }
    let Some(target) = plotly_call(checker, callee, &call.arguments) else {
        return;
    };
    for &(rule, check) in CALL_CHECKS {
        if checker.is_rule_enabled(rule) {
            check(checker, call, target);
        }
    }
}

#[inline]
pub fn check_attribute<'a>(_checker: &mut Checker<'a>, _attr: &'a ExprAttribute) {}

/// A function or class that a call reads from a plotly module.
#[derive(Clone, Copy)]
pub enum PlotlyCall<'a> {
    /// `px.<name>(...)`, or `df.plot.<name>(...)` in a file where pandas draws with plotly.
    Express(&'a str),
    /// `go.<name>(...)`.
    GraphObjects(&'a str),
}

fn plotly_call<'e>(
    checker: &Checker<'_>,
    callee: &'e ExprAttribute,
    arguments: &Arguments,
) -> Option<PlotlyCall<'e>> {
    let name = callee.attr.as_str();
    if let Some(module) = plotly_path(checker, &callee.value) {
        return match module.segments() {
            ["plotly", "express"] => Some(PlotlyCall::Express(name)),
            ["plotly", "graph_objects" | "graph_objs"] => Some(PlotlyCall::GraphObjects(name)),
            _ => None,
        };
    }
    // `df.plot.bar("a", "b")` passes x and y where `px.bar` takes the data frame.
    let is_plot = matches!(&*callee.value, Expr::Attribute(plot) if plot.attr.as_str() == "plot");
    (is_plot && arguments.args.is_empty() && pandas_backend::is_plotly(checker))
        .then_some(PlotlyCall::Express(name))
}

/// Resolve `expr` to its dotted path if its first name can only come from a `plotly` import.
fn plotly_path<'a: 'e, 'e>(checker: &Checker<'a>, expr: &'e Expr) -> Option<QualifiedName<'e>> {
    checker
        .semantic()
        .resolve_qualified_name(expr)
        .filter(|path| {
            path.segments().first() == Some(&"plotly")
                && checker.resolves_unambiguously_to_module(expr, "plotly")
        })
}

fn has_unpacked_keywords(arguments: &Arguments) -> bool {
    arguments
        .keywords
        .iter()
        .any(|keyword| keyword.arg.is_none())
}

/// Add `keywords`, written as `name=value`, after the last argument of a call.
fn append_keywords(checker: &Checker<'_>, arguments: &Arguments, keywords: &str) -> Option<Edit> {
    // A generator without its own parentheses must be the only argument.
    if matches!(&*arguments.args, [Expr::Generator(generator)] if !generator.parenthesized) {
        return None;
    }
    let last = checker
        .tokens()
        .in_range(arguments.range())
        .iter()
        .rev()
        .skip(1)
        .find(|token| !token.kind().is_trivia() && token.kind() != TokenKind::Comma)?;
    let separator = if arguments.is_empty() { "" } else { ", " };
    Some(Edit::insertion(
        format!("{separator}{keywords}"),
        last.end(),
    ))
}

/// Replace the last name of a dotted callee, such as `sunburst` in `px.sunburst`.
fn rename_callee(call: &ExprCall, name: &str) -> Option<Edit> {
    let callee = call.func.as_attribute_expr()?;
    Some(Edit::range_replacement(
        name.to_owned(),
        callee.attr.range(),
    ))
}

/// The value of `key` in `dict(key=value)` or `{"key": value}`.
fn mapping_value<'e>(checker: &Checker<'_>, mapping: &'e Expr, key: &str) -> Option<&'e Expr> {
    match mapping {
        Expr::Call(call) if checker.semantic().match_builtin_expr(&call.func, "dict") => call
            .arguments
            .find_keyword(key)
            .map(|keyword| &keyword.value),
        Expr::Dict(dict) => dict
            .items
            .iter()
            .find(|item| {
                item.key
                    .as_ref()
                    .is_some_and(|written| is_string(written, key))
            })
            .map(|item| &item.value),
        _ => None,
    }
}

fn is_string(expr: &Expr, text: &str) -> bool {
    matches!(expr, Expr::StringLiteral(literal) if literal.value.to_str() == text)
}

/// The last name of a callee, such as `sqrt` in `np.sqrt`.
fn last_name(callee: &Expr) -> Option<&str> {
    match callee {
        Expr::Name(name) => Some(name.id.as_str()),
        Expr::Attribute(attr) => Some(attr.attr.as_str()),
        _ => None,
    }
}

fn same(left: &Expr, right: &Expr) -> bool {
    ComparableExpr::from(left) == ComparableExpr::from(right)
}

fn is_number(expr: &Expr) -> bool {
    matches!(expr, Expr::NumberLiteral(number) if !number.value.is_complex())
}

#[cfg(feature = "typed")]
mod typed {
    use super::{
        all_caps_title, animation_frame, area_axis_without_zero, bar_axis_without_zero,
        boxed_axis_frame, dual_y_axis, explicit_grid, free_facet_scales, heatmap_smoothing,
        legend_instead_of_labels, pandas_backend, pie_chart, plotly_path, rainbow_colorscale,
        rotated_tick_labels, spline_line,
    };
    use crate::checker::Checker;
    use crate::diagnostic::{Evidence, Fact};
    use crate::edits::{in_f_string, remove_keyword_argument};
    use crate::registry::RuleMeta;
    use crate::types::{
        ImportWalkStatus, ProbeId, TypeEvidence, collect_imported_side_effects,
        expr_matches_probe_with_caller_propagation, prove_parameter_via_callers,
        unique_reaching_call,
    };
    use regex::Regex;
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{
        Arguments, Expr, ExprCall, ExprDict, ExprList, ExprTuple, Keyword, Operator,
        helpers::any_over_expr,
        traversal::{self, EnclosingSuite},
    };
    use ruff_text_size::{Ranged, TextRange};
    use std::sync::LazyLock;
    use ty_python_semantic::types::Type;

    pub(super) fn pandas_receiver<'a>(
        checker: &Checker<'a>,
        receiver: &'a Expr,
    ) -> Option<Evidence> {
        receiver_proof(
            checker,
            receiver,
            &[ProbeId::PandasDataFrame, ProbeId::PandasSeries],
        )
    }

    pub(super) fn member(checker: &Checker<'_>, target: &Expr) -> Option<Evidence> {
        let name = checker
            .facts()?
            .provider()
            .library_member(target, "plotly")?;
        Some(Evidence::new(
            target.range(),
            Fact::Type(TypeEvidence::matched_with(
                vec![],
                Some(format!("plotly.{name}")),
                Some("Resolved Plotly member".into()),
            )),
        ))
    }

    pub(super) fn figure<'a>(checker: &Checker<'a>, receiver: &'a Expr) -> Option<Evidence> {
        receiver_proof(checker, receiver, &[ProbeId::PlotlyFigureLike])
    }

    fn receiver_proof<'a>(
        checker: &Checker<'a>,
        receiver: &'a Expr,
        probes: &[ProbeId],
    ) -> Option<Evidence> {
        let facts = checker.facts()?;
        let function = checker.enclosing_function();
        let proof = probes
            .iter()
            .map(|&probe| {
                expr_matches_probe_with_caller_propagation(facts, function, receiver, probe)
            })
            .find(|proof| proof.matched)?;
        Some(Evidence::new(receiver.range(), Fact::Type(proof)))
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub(super) enum Kind<'a> {
        Express(&'a str),
        Graph(&'a str),
        Method(&'a str),
        Subplots,
        Axis,
        GraphProperty,
    }

    #[derive(Clone, Copy)]
    pub(super) struct Site<'a> {
        pub call: &'a ExprCall,
        pub kind: Kind<'a>,
    }

    impl<'a> Site<'a> {
        pub fn new(checker: &Checker<'a>, call: &'a ExprCall) -> Option<Self> {
            use Kind::{Axis, Express, Graph, Method, Subplots};
            let kind = if let Some(path) = plotly_path(checker, &call.func) {
                match path.segments() {
                    ["plotly", "express", _] => Express(&call.func.as_attribute_expr()?.attr),
                    ["plotly", "graph_objects" | "graph_objs", _] => {
                        Graph(&call.func.as_attribute_expr()?.attr)
                    }
                    [
                        "plotly",
                        "graph_objects" | "graph_objs",
                        "layout",
                        "XAxis" | "YAxis",
                    ] => Axis,
                    ["plotly", "graph_objects" | "graph_objs", _, _] => Kind::GraphProperty,
                    ["plotly", "subplots" | "tools", "make_subplots"] => Subplots,
                    _ => return None,
                }
            } else {
                let attr = call.func.as_attribute_expr()?;
                let name = attr.attr.as_str();
                if name == "update" || chained(name) {
                    Method(name)
                } else {
                    Express(pandas_kind(call)?)
                }
            };
            Some(Self { call, kind })
        }

        pub fn keyword(self, key: &str) -> Option<&'a Expr> {
            self.call.arguments.find_keyword(key).map(|k| &k.value)
        }

        pub fn receiver(self) -> Option<&'a Expr> {
            Some(&self.call.func.as_attribute_expr()?.value)
        }

        pub fn proof(self, checker: &Checker<'a>) -> Option<Evidence> {
            match self.kind {
                Kind::Method(_) => {
                    let receiver = self.receiver()?;
                    figure(checker, receiver)
                        .or_else(|| pandas_draw(checker, chain_origin(checker, receiver)?))
                }
                Kind::Express(_) | Kind::Subplots => {
                    if matches!(self.kind, Kind::Express(_))
                        && plotly_path(checker, &self.call.func).is_none()
                    {
                        return pandas_draw(checker, self.call);
                    }
                    let expr = checker.semantic().current_expression()?;
                    if expr.range() != self.call.range() {
                        return None;
                    }
                    figure(checker, expr)
                }
                Kind::Graph(_) | Kind::Axis | Kind::GraphProperty => {
                    let provider = checker.facts()?.provider();
                    if !matches!(
                        provider.inferred_type(&self.call.func)?,
                        Type::ClassLiteral(_)
                    ) {
                        return None;
                    }
                    member(checker, &self.call.func)
                }
            }
        }

        pub fn report(
            self,
            checker: &mut Checker<'a>,
            rule: &'static RuleMeta,
            range: TextRange,
            message: &str,
            fix: Option<Fix>,
        ) {
            if let Some(proof) = self.proof(checker) {
                report(checker, rule, range, message, proof, fix);
            }
        }
    }

    pub(super) fn report(
        checker: &mut Checker<'_>,
        rule: &'static RuleMeta,
        range: TextRange,
        message: &str,
        proof: Evidence,
        fix: Option<Fix>,
    ) {
        let mut diagnostic = checker.diagnostic(rule, range, message);
        diagnostic.evidence.push(proof);
        if !in_f_string(checker) {
            diagnostic.fix = fix;
        }
        checker.emit(diagnostic);
    }

    fn pandas_kind(call: &ExprCall) -> Option<&str> {
        let attr = call.func.as_attribute_expr()?;
        if !call.arguments.args.is_empty()
            || attr.value.as_attribute_expr()?.attr.as_str() != "plot"
        {
            return None;
        }
        match attr.attr.as_str() {
            "hist" => Some("histogram"),
            name @ ("bar" | "line" | "area" | "scatter" | "box") => Some(name),
            _ => None,
        }
    }

    fn pandas_draw<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> Option<Evidence> {
        pandas_kind(call)?;
        let plot = call.func.as_attribute_expr()?.value.as_attribute_expr()?;
        if !pandas_backend::is_plotly(checker) {
            return None;
        }
        let mut proof = pandas_receiver(checker, &plot.value)?;
        let provider = checker.facts()?.provider();
        let effects = collect_imported_side_effects(provider.db(), provider.program_file());
        if provider.is_shadowed("plotly")
            || effects.status != ImportWalkStatus::Complete
            || !effects.pandas_plotting_backend.is_plotly()
        {
            return None;
        }
        if let Fact::Type(fact) = &mut proof.fact {
            fact.note
                .get_or_insert_default()
                .push_str(" Pandas selects the Plotly backend.");
        }
        Some(proof)
    }

    fn chained(name: &str) -> bool {
        name.starts_with("update_") || name.starts_with("add_") || name.starts_with("for_each_")
    }

    /// A fluent method preserves its receiver, including pandas backend figures
    /// that ty alone sees as Any. Bound cyclic assignments and very deep chains.
    fn chain_origin<'a>(checker: &Checker<'a>, mut expr: &'a Expr) -> Option<&'a ExprCall> {
        let facts = checker.facts()?;
        for _ in 0..32 {
            let call = unique_reaching_call(facts, expr)?;
            let Some(attr) = call.func.as_attribute_expr().filter(|a| chained(&a.attr)) else {
                return Some(call);
            };
            expr = &attr.value;
        }
        None
    }

    /// Shape-specific rules need the constructor as well as a nominal Figure.
    /// Follow the reaching assignment and require agreement across every caller.
    pub(super) fn constructed_by<'a>(
        checker: &Checker<'a>,
        receiver: &'a Expr,
        predicate: impl Fn(Site<'a>) -> bool,
    ) -> bool {
        let Some(facts) = checker.facts() else {
            return false;
        };
        let matches = |expr: &'a Expr| {
            let Some(call) = chain_origin(checker, expr) else {
                return false;
            };
            let kind = if let Some(name) = facts.provider().library_member(&call.func, "plotly") {
                let Some((module, _)) = name.rsplit_once('.') else {
                    return false;
                };
                let Some(attr) = call.func.as_attribute_expr() else {
                    return false;
                };
                match module {
                    "express" => Kind::Express(&attr.attr),
                    "graph_objects" | "graph_objs" => Kind::Graph(&attr.attr),
                    "subplots" | "tools" if attr.attr.as_str() == "make_subplots" => Kind::Subplots,
                    _ => return false,
                }
            } else if let Some(kind) = pandas_kind(call)
                && pandas_draw(checker, call).is_some()
            {
                Kind::Express(kind)
            } else if Site::new(checker, call).is_some_and(|s| s.kind == Kind::Subplots) {
                Kind::Subplots
            } else {
                return false;
            };
            predicate(Site { call, kind })
        };
        if matches(receiver) {
            return true;
        }
        let (Some(function), Expr::Name(name)) = (checker.enclosing_function(), receiver) else {
            return false;
        };
        prove_parameter_via_callers(facts, function, name, matches).proven
    }

    pub(super) fn graph_trace(checker: &Checker<'_>, call: &ExprCall, name: &str) -> bool {
        let Some(attr) = call.func.as_attribute_expr() else {
            return false;
        };
        if attr.attr.as_str() != name {
            return false;
        }
        let Some(facts) = checker.facts() else {
            return false;
        };
        let provider = facts.provider();
        matches!(provider.inferred_type(&call.func), Some(Type::ClassLiteral(_)))
            && provider.library_member(&call.func, "plotly").is_some_and(|path| {
                matches!(path.split_once('.'), Some(("graph_objects" | "graph_objs", member)) if member == name)
            })
    }

    pub(super) fn suite<'a>(checker: &Checker<'a>) -> Option<EnclosingSuite<'a>> {
        enclosing_suites(checker).next()
    }

    pub(super) fn enclosing_suites<'a>(
        checker: &Checker<'a>,
    ) -> impl Iterator<Item = EnclosingSuite<'a>> {
        let mut statements = checker.semantic().current_statements().peekable();
        std::iter::from_fn(move || {
            let stmt = statements.next()?;
            if stmt.is_function_def_stmt() || stmt.is_class_def_stmt() {
                return None;
            }
            match statements.peek() {
                Some(&parent) => traversal::suite(stmt, parent),
                None => EnclosingSuite::new(checker.module_body(), stmt.into()),
            }
        })
    }

    /// Compare complete reaching definitions, not the spelling of a reused figure variable.
    pub(super) fn same_figure(checker: &Checker<'_>, first: &Expr, second: &Expr) -> bool {
        let (Some(facts), Expr::Name(a), Expr::Name(b)) = (checker.facts(), first, second) else {
            return false;
        };
        a.id == b.id
            && facts
                .local_definitions(a)
                .is_some_and(|defs| defs.len() == 1 && Some(defs) == facts.local_definitions(b))
    }

    pub(super) fn moving_cell(checker: &Checker<'_>, call: &ExprCall) -> bool {
        if !checker.in_loop() {
            return false;
        }
        [("row", 1), ("col", 2)]
            .into_iter()
            .filter_map(|(name, index)| call.arguments.find_argument_value(name, index))
            .any(|cell| {
                any_over_expr(cell, |expr| {
                    let Expr::Name(name) = expr else { return false };
                    let Some(id) = checker.semantic().resolve_name(name) else {
                        return false;
                    };
                    let binding = checker.semantic().binding(id);
                    checker
                        .semantic()
                        .current_statements()
                        .take_while(|stmt| !stmt.is_function_def_stmt())
                        .any(|stmt| {
                            stmt.is_for_stmt() && stmt.range().contains_range(binding.range())
                        })
                })
            })
    }

    pub(super) fn facetable(name: &str) -> bool {
        matches!(
            name,
            "area"
                | "bar"
                | "box"
                | "choropleth"
                | "density_contour"
                | "density_heatmap"
                | "ecdf"
                | "funnel"
                | "histogram"
                | "imshow"
                | "line"
                | "line_geo"
                | "scatter"
                | "scatter_geo"
                | "strip"
                | "timeline"
                | "violin"
        )
    }

    pub(super) fn has_any(args: &Arguments, keys: &[&str]) -> bool {
        keys.iter().any(|key| args.find_keyword(key).is_some())
    }

    pub(super) fn remove(checker: &Checker<'_>, args: &Arguments, kw: &Keyword) -> Option<Fix> {
        remove_keyword_argument(args, kw, checker.tokens(), checker.source()).map(Fix::unsafe_edit)
    }

    pub(super) fn replace(checker: &Checker<'_>, value: &Expr, replacement: &str) -> Option<Fix> {
        (!checker.indexer().comment_ranges().intersects(value.range())).then(|| {
            Fix::unsafe_edit(Edit::range_replacement(
                replacement.to_owned(),
                value.range(),
            ))
        })
    }

    pub(super) fn cut_range(checker: &Checker<'_>, value: &Expr) -> Option<Fix> {
        static POSITIVE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^([1-9][0-9]{0,7})(?:\.[0-9]*)?$").expect("valid positive decimal")
        });
        let [low, high] = value.as_list_expr()?.elts.as_slice() else {
            return None;
        };
        let digits = |expr: &Expr| POSITIVE.captures(checker.slice(expr)).map(|c| c[1].len());
        let first = digits(low)?;
        (first <= 7 && (first..=first + 1).contains(&digits(high)?))
            .then(|| Fix::unsafe_edit(Edit::range_replacement("0".into(), low.range())))
    }

    pub(super) fn log_axis(checker: &Checker<'_>) -> bool {
        static LOG: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\blog(_y)?\b").expect("valid log axis pattern"));
        LOG.is_match(checker.source())
    }

    pub(super) fn y_range<'a>(checker: &Checker<'_>, site: Site<'a>) -> Option<&'a Expr> {
        match site.kind {
            Kind::Method("update_yaxes") => site.keyword("range"),
            Kind::Method("update_layout") => site
                .keyword("yaxis_range")
                .or_else(|| super::mapping_value(checker, site.keyword("yaxis")?, "range")),
            _ => None,
        }
    }

    #[derive(Clone, Copy)]
    pub(super) enum Settings<'a> {
        Arguments(&'a Arguments),
        Dict(&'a ExprDict),
    }

    #[derive(Clone, Copy)]
    pub(super) struct Setting<'a> {
        pub name: &'a str,
        pub value: &'a Expr,
        range: TextRange,
        pub container: Settings<'a>,
        pub parent: Option<&'a str>,
    }

    impl<'a> Settings<'a> {
        pub fn fields(self, parent: Option<&'a str>) -> impl Iterator<Item = Setting<'a>> {
            let (keywords, items) = match self {
                Self::Arguments(args) => (args.keywords.as_ref(), &[][..]),
                Self::Dict(dict) => (&[][..], dict.items.as_slice()),
            };
            keywords
                .iter()
                .filter_map(move |kw| {
                    Some(Setting {
                        name: kw.arg.as_deref()?,
                        value: &kw.value,
                        range: kw.range(),
                        container: self,
                        parent,
                    })
                })
                .chain(items.iter().filter_map(move |item| {
                    Some(Setting {
                        name: item.key.as_ref()?.as_string_literal_expr()?.value.to_str(),
                        value: &item.value,
                        range: item.range(),
                        container: self,
                        parent,
                    })
                }))
        }
    }

    impl<'a> Setting<'a> {
        // DictItem's own range excludes parentheses around the key and value.
        pub fn written_range(self, checker: &Checker<'_>) -> TextRange {
            let Settings::Dict(dict) = self.container else {
                return self.range;
            };
            let Some(key) = dict
                .items
                .iter()
                .find(|item| item.range() == self.range)
                .and_then(|item| item.key.as_ref())
            else {
                return self.range;
            };
            let written = |expr: &Expr| {
                ruff_python_ast::token::parenthesized_range(
                    expr.into(),
                    dict.into(),
                    checker.tokens(),
                )
                .unwrap_or_else(|| expr.range())
            };
            written(key).cover(written(self.value))
        }

        pub fn axis_key(self, site: Site<'a>) -> Option<&'a str> {
            match (site.kind, self.parent) {
                (Kind::Axis | Kind::Method("update_xaxes" | "update_yaxes"), None) => {
                    Some(self.name)
                }
                (
                    Kind::Graph("Layout" | "Figure" | "FigureWidget")
                    | Kind::Method("update_layout"),
                    Some(name),
                ) if axis(name) => Some(self.name),
                (Kind::Graph("Layout") | Kind::Method("update_layout"), None) => {
                    let (name, key) = self.name.split_once('_')?;
                    axis(name).then_some(key)
                }
                _ => None,
            }
        }

        pub fn remove(self, checker: &Checker<'_>) -> Option<Fix> {
            let Settings::Arguments(args) = self.container else {
                return None;
            };
            remove(checker, args, args.find_keyword(self.name)?)
        }
    }

    fn axis(name: &str) -> bool {
        name.strip_prefix("xaxis")
            .or_else(|| name.strip_prefix("yaxis"))
            .is_some_and(|suffix| suffix.bytes().all(|c| c.is_ascii_digit()))
    }

    fn check_settings<'a>(
        checker: &mut Checker<'a>,
        site: Site<'a>,
        settings: Settings<'a>,
        parent: Option<&'a str>,
    ) {
        if let Settings::Arguments(args) = settings {
            // Figure accepts data, layout and frames. For updates only the
            // first argument is a patch; later arguments can be selectors.
            let positional = match site.kind {
                Kind::Express(_) | Kind::Subplots if parent.is_none() => 0,
                Kind::Graph("Figure" | "FigureWidget") if parent.is_none() => 3,
                _ => 1,
            };
            for arg in args.args.iter().take(positional) {
                nested_settings(checker, site, parent, arg);
            }
            for kw in args.keywords.iter().filter(|kw| kw.arg.is_none()) {
                nested_settings(checker, site, parent, &kw.value);
            }
        }
        for field in settings.fields(parent) {
            if checker.is_rule_enabled(&all_caps_title::RULE) {
                all_caps_title::check(checker, site, field);
            }
            if checker.is_rule_enabled(&rainbow_colorscale::RULE) {
                rainbow_colorscale::check(checker, site, field);
            }
            if checker.is_rule_enabled(&dual_y_axis::RULE) {
                dual_y_axis::check(checker, site, field);
            }
            if let Some(key) = field.axis_key(site) {
                match key {
                    "mirror" if checker.is_rule_enabled(&boxed_axis_frame::RULE) => {
                        boxed_axis_frame::check(checker, site, field);
                    }
                    "tickangle" if checker.is_rule_enabled(&rotated_tick_labels::RULE) => {
                        rotated_tick_labels::check(checker, site, field);
                    }
                    "showgrid" | "gridcolor" if checker.is_rule_enabled(&explicit_grid::RULE) => {
                        explicit_grid::check(checker, site, field, key);
                    }
                    _ => {}
                }
            }
            nested_settings(checker, site, Some(field.name), field.value);
        }
    }

    fn nested_settings<'a>(
        checker: &mut Checker<'a>,
        site: Site<'a>,
        key: Option<&'a str>,
        value: &'a Expr,
    ) {
        match value {
            Expr::Dict(dict) => check_settings(checker, site, Settings::Dict(dict), key),
            Expr::Call(call) if checker.semantic().match_builtin_expr(&call.func, "dict") => {
                check_settings(checker, site, Settings::Arguments(&call.arguments), key);
            }
            Expr::ListComp(comp) if key == Some("specs") => {
                nested_settings(checker, site, key, &comp.elt);
            }
            Expr::BinOp(op) if key == Some("specs") && op.op == Operator::Mult => {
                nested_settings(checker, site, key, &op.left);
                nested_settings(checker, site, key, &op.right);
            }
            Expr::List(ExprList { elts, .. }) | Expr::Tuple(ExprTuple { elts, .. })
                if matches!(key, None | Some("specs" | "data" | "frames" | "traces")) =>
            {
                for entry in elts {
                    nested_settings(checker, site, key, entry);
                }
            }
            _ => {}
        }
    }

    pub(super) fn check_call<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
        use Kind::{Express, Graph, Method};
        let Some(site) = Site::new(checker, call) else {
            return;
        };
        let kind = site.kind;
        if matches!(
            kind,
            Express(_) | Graph("Figure" | "FigureWidget") | Method("update")
        ) && checker.is_rule_enabled(&animation_frame::RULE)
        {
            animation_frame::check(checker, site);
        }
        if matches!(
            kind,
            Express("area") | Method("update_layout" | "update_yaxes")
        ) && checker.is_rule_enabled(&area_axis_without_zero::RULE)
        {
            area_axis_without_zero::check(checker, site);
        }
        if matches!(
            kind,
            Express("bar" | "histogram")
                | Graph("Figure" | "FigureWidget")
                | Method("update_layout" | "update_yaxes")
        ) && checker.is_rule_enabled(&bar_axis_without_zero::RULE)
        {
            bar_axis_without_zero::check(checker, site);
        }
        if matches!(kind, Method("update_xaxes" | "update_yaxes" | "add_trace"))
            && checker.is_rule_enabled(&free_facet_scales::RULE)
        {
            free_facet_scales::check(checker, site);
        }
        if matches!(
            kind,
            Graph("Heatmap" | "Histogram2d" | "Image") | Method("update_traces")
        ) && checker.is_rule_enabled(&heatmap_smoothing::RULE)
        {
            heatmap_smoothing::check(checker, site);
        }
        if matches!(
            kind,
            Express("line") | Graph("Figure" | "FigureWidget") | Method("add_trace")
        ) && checker.is_rule_enabled(&legend_instead_of_labels::RULE)
        {
            legend_instead_of_labels::check(checker, site);
        }
        if matches!(kind, Express("pie") | Graph("Pie"))
            && checker.is_rule_enabled(&pie_chart::RULE)
        {
            pie_chart::check(checker, site);
        }
        if checker.is_rule_enabled(&spline_line::RULE) {
            spline_line::check(checker, site);
        }
        if kind != Method("update") {
            check_settings(checker, site, Settings::Arguments(&call.arguments), None);
        }
    }
}
