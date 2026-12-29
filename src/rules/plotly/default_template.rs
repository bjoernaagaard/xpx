use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "plotly/default-template",
    name: "default-template",
    pack: Pack::Plotly,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Choose an intentional Plotly theme instead of a tinted grid.",
};

#[cfg(feature = "typed")]
pub(crate) use typed::{TemplateState, check, check_stmt, finish};

#[cfg(feature = "typed")]
mod typed {
    use std::sync::LazyLock;

    use regex::Regex;
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{Expr, ExprAttribute, ExprCall, Stmt};
    use ruff_python_semantic::ScopeKind;
    use ruff_text_size::{Ranged, TextRange};

    use super::RULE;
    use crate::checker::Checker;
    use crate::diagnostic::{Evidence, Fact};
    use crate::rules::plotly::{is_string, plotly_path};
    use crate::types::{
        ImportWalkStatus, ProbeId, TypeEvidence, TypeProvider, collect_imported_side_effects,
        expr_matches_probe_with_caller_propagation,
    };

    /// Keep the first use of each API during the checker walk. Later calls may add
    /// traces to an empty figure or choose a theme for the entire file.
    #[derive(Default)]
    pub(crate) struct TemplateState {
        customized: std::cell::OnceCell<bool>,
        express_import: Option<TextRange>,
        graph_import: Option<TextRange>,
        backend: Option<TextRange>,
        express: Option<Evidence>,
        graph: Option<Evidence>,
        pandas: Option<Evidence>,
        imports_plotly: bool,
        area_trace: bool,
        other_trace: bool,
    }

    impl TemplateState {
        fn import(&mut self, module: &str, range: TextRange) {
            self.imports_plotly = true;
            match module {
                "express" => {
                    self.express_import.get_or_insert(range);
                }
                "graph_objects" | "graph_objs" => {
                    self.graph_import.get_or_insert(range);
                }
                _ => {}
            }
        }

        fn trace(&mut self, name: &str) {
            match name {
                "Pie" | "Treemap" | "Sunburst" | "Icicle" | "Funnelarea" | "Parcoords"
                | "Parcats" | "Sankey" | "Table" | "Indicator" => self.other_trace = true,
                "Layout" | "Frame" => {}
                _ if name.starts_with(char::is_uppercase) => self.area_trace = true,
                _ => {}
            }
        }
    }

    pub(crate) fn check_stmt(checker: &mut Checker<'_>, stmt: &Stmt) {
        match stmt {
            Stmt::Import(import) if checker.semantic().at_top_level() => {
                for alias in &import.names {
                    if alias.name.as_str() == "plotly" {
                        checker.plotly_templates.imports_plotly = true;
                    } else if let Some(module) = alias.name.as_str().strip_prefix("plotly.") {
                        checker.plotly_templates.import(module, stmt.range());
                    }
                }
            }
            Stmt::ImportFrom(import) if checker.semantic().at_top_level() && import.level == 0 => {
                let Some(module) = import.module.as_deref() else {
                    return;
                };
                if module == "plotly" {
                    for alias in &import.names {
                        checker
                            .plotly_templates
                            .import(alias.name.as_str(), stmt.range());
                    }
                } else if let Some(module) = module.strip_prefix("plotly.") {
                    checker.plotly_templates.import(module, stmt.range());
                }
            }
            Stmt::Assign(assign) => {
                for target in &assign.targets {
                    if is_string(&assign.value, "plotly")
                        && checker.semantic().at_top_level()
                        && checker.semantic().matches_qualified_name(
                            target,
                            &["pandas", "options", "plotting", "backend"],
                        )
                        && checker.resolves_unambiguously_to_module(target, "pandas")
                    {
                        checker.plotly_templates.backend = Some(stmt.range());
                    }
                    if tinted(&assign.value)
                        && plotly_path(checker, target).is_some_and(|path| {
                            path.segments() == ["plotly", "io", "templates", "default"]
                        })
                        && let Some(proof) = member(checker, target)
                    {
                        report_tint(checker, &assign.value, proof);
                        break;
                    }
                }
            }
            _ => {}
        }
    }

    pub(crate) fn check<'a>(
        checker: &mut Checker<'a>,
        call: &'a ExprCall,
        attr: &'a ExprAttribute,
    ) {
        let name = attr.attr.as_str();
        if name == "set_option"
            && checker.semantic().at_top_level()
            && let [key, value] = &*call.arguments.args
            && call.arguments.keywords.is_empty()
            && is_string(key, "plotting.backend")
            && is_string(value, "plotly")
            && checker
                .semantic()
                .matches_qualified_name(&call.func, &["pandas", "set_option"])
            && checker.resolves_unambiguously_to_module(&call.func, "pandas")
        {
            checker.plotly_templates.backend = Some(call.range());
        }
        let template = ["template", "layout_template"]
            .into_iter()
            .filter_map(|key| call.arguments.find_keyword(key))
            .map(|kw| &kw.value)
            .find(|value| tinted(value));
        if name == "update_layout" {
            if let Some(value) = template
                && let Some(proof) = figure(checker, &attr.value)
            {
                report_tint(checker, value, proof);
            }
            return;
        }
        if checker.plotly_templates.graph_import.is_some()
            && name.starts_with("add_")
            && !matches!(
                name,
                "add_annotation"
                    | "add_shape"
                    | "add_layout_image"
                    | "add_trace"
                    | "add_traces"
                    | "add_vline"
                    | "add_hline"
                    | "add_vrect"
                    | "add_hrect"
            )
            && figure(checker, &attr.value).is_some()
        {
            checker.plotly_templates.area_trace = true;
        }
        if let Expr::Attribute(plot) = &*attr.value
            && plot.attr.as_str() == "plot"
        {
            pandas(checker, call, &plot.value, name, template);
            return;
        }
        let Some(expr) = checker.semantic().current_expression() else {
            return;
        };
        let Some(path) = plotly_path(checker, &attr.value) else {
            return;
        };
        match path.segments() {
            ["plotly", "express"] => {
                if has_plot_area(name)
                    && checker.plotly_templates.express.is_none()
                    && !customized(checker)
                {
                    checker.plotly_templates.express = figure(checker, expr);
                }
            }
            ["plotly", "graph_objects" | "graph_objs"] => {
                if matches!(name, "Figure" | "FigureWidget") {
                    if checker.plotly_templates.graph.is_none() && !customized(checker) {
                        checker.plotly_templates.graph = figure(checker, expr);
                    }
                } else if name != "Layout" {
                    checker.plotly_templates.trace(name);
                    return;
                }
            }
            _ => return,
        }
        if let Some(value) = template
            && let Some(proof) = member(checker, &call.func)
        {
            report_tint(checker, value, proof);
        }
    }

    fn has_plot_area(name: &str) -> bool {
        name.starts_with(char::is_lowercase)
            && !matches!(
                name,
                "pie"
                    | "treemap"
                    | "sunburst"
                    | "icicle"
                    | "funnel_area"
                    | "parallel_coordinates"
                    | "parallel_categories"
                    | "get_trendline_results"
                    | "set_mapbox_access_token"
            )
    }

    fn pandas<'a>(
        checker: &mut Checker<'a>,
        call: &ExprCall,
        receiver: &'a Expr,
        name: &str,
        template: Option<&Expr>,
    ) {
        if !matches!(
            name,
            "line" | "bar" | "barh" | "area" | "scatter" | "box" | "hist"
        ) || (template.is_none() && checker.plotly_templates.backend.is_none())
            || call
                .arguments
                .find_keyword("backend")
                .is_some_and(|kw| !is_string(&kw.value, "plotly"))
        {
            return;
        }
        if let Some(value) = template {
            if call.arguments.args.is_empty()
                && let Some(proof) = pandas_receiver(checker, receiver)
            {
                report_tint(checker, value, proof);
            }
        } else if checker.plotly_templates.pandas.is_none() && !customized(checker) {
            checker.plotly_templates.pandas = pandas_receiver(checker, receiver);
        }
    }

    fn pandas_receiver(checker: &Checker<'_>, receiver: &Expr) -> Option<Evidence> {
        let provider = checker.facts()?.provider();
        let effects = collect_imported_side_effects(provider.db(), provider.program_file());
        if effects.status != ImportWalkStatus::Complete
            || !effects.pandas_plotting_backend.is_plotly()
        {
            return None;
        }
        let proof = [ProbeId::PandasDataFrame, ProbeId::PandasSeries]
            .into_iter()
            .map(|id| provider.matches_probe(receiver, id))
            .find(|e| e.matched)?;
        Some(Evidence {
            range: receiver.range(),
            fact: Fact::Type(proof),
        })
    }

    fn member(checker: &Checker<'_>, target: &Expr) -> Option<Evidence> {
        let name = checker
            .facts()?
            .provider()
            .library_member(target, "plotly")?;
        Some(Evidence {
            range: target.range(),
            fact: Fact::Type(TypeEvidence::matched_with(
                vec![],
                Some(format!("plotly.{name}")),
                Some("Resolved Plotly member".into()),
            )),
        })
    }

    fn figure<'a>(checker: &Checker<'a>, receiver: &'a Expr) -> Option<Evidence> {
        let facts = checker.facts()?;
        let function = match checker.semantic().current_scope().kind {
            ScopeKind::Function(function) => Some(function),
            _ => None,
        };
        let proof = [ProbeId::PlotlyFigure, ProbeId::PlotlyFigureWidget]
            .into_iter()
            .map(|probe| {
                expr_matches_probe_with_caller_propagation(facts, function, receiver, probe)
            })
            .find(|proof| proof.matched)?;
        Some(Evidence {
            range: receiver.range(),
            fact: Fact::Type(proof),
        })
    }

    fn tinted(value: &Expr) -> bool {
        matches!(value, Expr::StringLiteral(s) if matches!(s.value.to_str(), "plotly" | "ggplot2" | "seaborn"))
    }

    fn report_tint(checker: &mut Checker<'_>, value: &Expr, proof: Evidence) {
        let mut diagnostic = checker.diagnostic(&RULE, value.range(),
            format!("The template {} tints the plot area and draws a grid. Choose a non-tinted template such as simple_white.", checker.slice(value)));
        diagnostic.evidence.push(proof);
        if !checker.indexer().comment_ranges().intersects(value.range()) {
            diagnostic.fix = Some(Fix::unsafe_edit(Edit::range_replacement(
                "\"simple_white\"".into(),
                value.range(),
            )));
        }
        checker.emit(diagnostic);
    }

    fn customized(checker: &Checker<'_>) -> bool {
        // The curated file-wide exception includes mentions in strings and comments,
        // but excludes hovertemplate, texttemplate and the default-template marker.
        static CUSTOMIZED: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(^|[^-a-zA-Z])template|plot_bgcolor|streamlit")
                .expect("valid Plotly theme pattern")
        });
        *checker
            .plotly_templates
            .customized
            .get_or_init(|| CUSTOMIZED.is_match(checker.source()))
    }

    pub(crate) fn finish(checker: &mut Checker<'_>) {
        let state = std::mem::take(&mut checker.plotly_templates);
        let go = state
            .graph
            .filter(|_| !state.other_trace || state.area_trace);
        let express_only = go.is_none();
        let candidate = if state.imports_plotly {
            state
                .express_import
                .or(state.graph_import)
                .zip(go.or(state.express))
        } else {
            state.backend.zip(state.pandas)
        };
        let Some((range, mut proof)) = candidate else {
            return;
        };
        let Some(facts) = checker.facts() else { return };
        let provider = facts.provider();
        if provider.is_shadowed("plotly") {
            return;
        }
        let effects = collect_imported_side_effects(provider.db(), provider.program_file());
        if effects.status != ImportWalkStatus::Complete
            || effects.plotly_global_template.may_be_set()
            || (express_only && effects.plotly_express_template.may_be_set())
        {
            return;
        }
        let Fact::Type(evidence) = &mut proof.fact;
        evidence.note = Some("No applicable template found in the module or its imports".into());
        let mut diagnostic = checker.diagnostic(&RULE, range,
            "Plotly uses its tinted default grid here. Choose a template or set plotly.io.templates.default once.");
        diagnostic.evidence.push(proof);
        checker.emit(diagnostic);
    }
}
