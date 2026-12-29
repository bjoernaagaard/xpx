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
    use ruff_python_ast::{Expr, ExprCall, Stmt};
    use ruff_text_size::{Ranged, TextRange};

    use super::RULE;
    use crate::checker::Checker;
    use crate::diagnostic::{Diagnostic, Evidence, Fact};
    use crate::edits::in_f_string;
    use crate::rules::plotly::{is_string, plotly_path};
    use crate::types::module_effects::option_call_backend;
    use crate::types::{
        ImportWalkStatus, ObjectLibrary, ProbeId, TypeEvidence, collect_imported_side_effects,
        expr_matches_probe_with_caller_propagation,
    };

    /// Keep the first use of each API during the checker walk. Later calls may add
    /// traces to an empty figure or choose a theme for the entire file.
    #[derive(Default)]
    pub(crate) struct TemplateState {
        customized: std::cell::OnceCell<bool>,
        express_import: Option<TextRange>,
        graph_import: Option<TextRange>,
        backend: Backend,
        pandas_tints: Vec<Diagnostic>,
        express: Option<Evidence>,
        graph: Option<Evidence>,
        pandas: Option<PandasDraw>,
        imports_plotly: bool,
        area_trace: bool,
        other_trace: bool,
    }

    // The curated backend variant needs a plot call, but the receiver
    // can be unknown after an unstubbed pandas operation.
    struct PandasDraw {
        receiver: Option<Evidence>,
    }

    #[derive(Default)]
    struct Backend {
        first: Option<TextRange>,
        conflict: bool,
    }

    impl Backend {
        fn record(&mut self, top_level: Option<TextRange>, plotly: bool) {
            if !plotly {
                self.conflict = true;
            } else if self.first.is_none() {
                self.first = top_level;
            }
        }
    }

    impl TemplateState {
        pub(crate) fn new(imports_plotly: bool) -> Self {
            Self {
                imports_plotly,
                ..Self::default()
            }
        }

        fn import(&mut self, module: &str, range: TextRange) {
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
                    if let Some(module) = alias.name.as_str().strip_prefix("plotly.") {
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
                    if checker.semantic().matches_qualified_name(
                        target,
                        &["pandas", "options", "plotting", "backend"],
                    ) && checker.resolves_unambiguously_to_module(target, "pandas")
                        && checker.facts().is_some_and(|facts| {
                            facts.provider().library_member(target, "pandas").is_some()
                        })
                    {
                        let top_level = checker.semantic().at_top_level().then_some(stmt.range());
                        checker
                            .plotly_templates
                            .backend
                            .record(top_level, is_string(&assign.value, "plotly"));
                    }
                    if tinted(&assign.value)
                        && plotly_path(checker, target).is_some_and(|path| {
                            path.segments() == ["plotly", "io", "templates", "default"]
                        })
                        && let Some(proof) = member(checker, target)
                    {
                        report_tint(checker, assign.value.range(), proof);
                        break;
                    }
                }
            }
            _ => {}
        }
    }

    fn intact_option_function(checker: &Checker<'_>, func: &Expr, reset: bool) -> bool {
        let Some(facts) = checker.facts() else {
            return false;
        };
        let provider = facts.provider();
        if func.is_name_expr() {
            // A direct from-import has no module expression to inspect.
            let path = if reset {
                "pandas.reset_option"
            } else {
                "pandas.set_option"
            };
            !provider.member_written(path)
        } else {
            provider.library_member(func, "pandas").is_some()
        }
    }

    fn check_backend(checker: &mut Checker<'_>, call: &ExprCall) {
        if call
            .arguments
            .find_keyword("backend")
            .is_some_and(|kw| !is_string(&kw.value, "plotly"))
        {
            checker.plotly_templates.backend.conflict = true;
        }
        let semantic = checker.semantic();
        let reset = semantic.matches_qualified_name(&call.func, &["pandas", "reset_option"]);
        if (reset || semantic.matches_qualified_name(&call.func, &["pandas", "set_option"]))
            && checker.resolves_unambiguously_to_module(&call.func, "pandas")
            && intact_option_function(checker, &call.func, reset)
            && let Some(backend) = option_call_backend(call, reset)
        {
            // Only the exact two-argument selection is a curated positive.
            // Ambiguous patterns, resets and competing choices veto it.
            let plotly = backend.is_plotly()
                && call.arguments.keywords.is_empty()
                && matches!(&*call.arguments.args, [key, _] if is_string(key, "plotting.backend"));
            checker
                .plotly_templates
                .backend
                .record(semantic.at_top_level().then_some(call.range()), plotly);
        }
    }

    pub(crate) fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
        check_backend(checker, call);
        let Expr::Attribute(attr) = &*call.func else {
            return;
        };
        let name = attr.attr.as_str();
        let template = ["template", "layout_template"]
            .into_iter()
            .filter_map(|key| call.arguments.find_keyword(key))
            .map(|kw| &kw.value)
            .find(|value| tinted(value));
        if name == "update_layout" {
            if let Some(value) = template
                && let Some(proof) = figure(checker, &attr.value)
                && intact_method(checker, &proof, name)
            {
                report_tint(checker, value.range(), proof);
            }
            return;
        }
        if name.starts_with("add_")
            && !checker.plotly_templates.area_trace
            && !customized(checker)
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
        let express = match path.segments() {
            ["plotly", "express"] => true,
            ["plotly", "graph_objects" | "graph_objs"] => match name {
                "Figure" | "FigureWidget" => false,
                "Layout" => {
                    if let Some(value) = template
                        && let Some(proof) = member(checker, &call.func)
                    {
                        report_tint(checker, value.range(), proof);
                    }
                    return;
                }
                _ => {
                    checker.plotly_templates.trace(name);
                    return;
                }
            },
            _ => return,
        };
        // A structural px.* match alone cannot establish that an unknown or
        // reassigned member constructs a figure.
        let needs_figure = if express {
            has_plot_area(name) && checker.plotly_templates.express.is_none()
        } else {
            checker.plotly_templates.graph.is_none()
        };
        if template.is_none() && (!needs_figure || customized(checker)) {
            return;
        }
        if checker
            .facts()
            .and_then(|facts| facts.provider().library_member(&call.func, "plotly"))
            .is_none()
        {
            return;
        }
        let Some(proof) = figure(checker, expr) else {
            return;
        };
        if let Some(value) = template {
            report_tint(checker, value.range(), proof);
        } else if express {
            checker.plotly_templates.express = Some(proof);
        } else {
            checker.plotly_templates.graph = Some(proof);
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
        ) {
            return;
        }
        if let Some(value) = template {
            if call.arguments.args.is_empty()
                && let Some(proof) = pandas_receiver(checker, receiver)
                && intact_method(checker, &proof, "plot")
            {
                // Capture fix eligibility while the enclosing f-string is still in scope.
                let diagnostic = tint_diagnostic(checker, value.range(), proof);
                checker.plotly_templates.pandas_tints.push(diagnostic);
            }
        } else if checker.plotly_templates.pandas.is_none()
            && !customized(checker)
            && let Some(facts) = checker.facts()
        {
            let proof = pandas_receiver(checker, receiver);
            if proof.is_some() || !facts.is_foreign_frame(receiver, ObjectLibrary::Pandas) {
                checker.plotly_templates.pandas = Some(PandasDraw { receiver: proof });
            }
        }
    }

    fn intact_method(checker: &Checker<'_>, proof: &Evidence, name: &str) -> bool {
        let Fact::Type(evidence) = &proof.fact else {
            return false;
        };
        checker.facts().is_some_and(|facts| {
            !facts
                .provider()
                .method_written(&evidence.matched_fqns, name)
        })
    }

    fn pandas_receiver<'a>(checker: &Checker<'a>, receiver: &'a Expr) -> Option<Evidence> {
        receiver_proof(
            checker,
            receiver,
            [ProbeId::PandasDataFrame, ProbeId::PandasSeries],
        )
    }

    fn member(checker: &Checker<'_>, target: &Expr) -> Option<Evidence> {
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

    fn figure<'a>(checker: &Checker<'a>, receiver: &'a Expr) -> Option<Evidence> {
        receiver_proof(
            checker,
            receiver,
            [ProbeId::PlotlyFigure, ProbeId::PlotlyFigureWidget],
        )
    }

    fn receiver_proof<'a>(
        checker: &Checker<'a>,
        receiver: &'a Expr,
        probes: [ProbeId; 2],
    ) -> Option<Evidence> {
        let facts = checker.facts()?;
        let function = checker.enclosing_function();
        let proof = probes
            .into_iter()
            .map(|probe| {
                expr_matches_probe_with_caller_propagation(facts, function, receiver, probe)
            })
            .find(|proof| proof.matched)?;
        Some(Evidence::new(receiver.range(), Fact::Type(proof)))
    }

    fn tinted(value: &Expr) -> bool {
        matches!(value, Expr::StringLiteral(s) if matches!(s.value.to_str(), "plotly" | "ggplot2" | "seaborn"))
    }

    fn report_tint(checker: &mut Checker<'_>, value: TextRange, proof: Evidence) {
        checker.emit(tint_diagnostic(checker, value, proof));
    }

    fn tint_diagnostic(checker: &Checker<'_>, value: TextRange, proof: Evidence) -> Diagnostic {
        let mut diagnostic = checker.diagnostic(&RULE, value,
            format!("The template {} tints the plot area and draws a grid. Choose a non-tinted template such as simple_white.", checker.slice(value)));
        diagnostic.evidence.push(proof);
        if !in_f_string(checker) && !checker.indexer().comment_ranges().intersects(value) {
            diagnostic.fix = Some(Fix::unsafe_edit(Edit::range_replacement(
                "\"simple_white\"".into(),
                value,
            )));
        }
        diagnostic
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
        // A top-level import anchors only its own proven use. An unused px
        // import must not take the location of a go.Figure report, or vice versa.
        let graph = state.graph_import.zip(go);
        let express = state.express_import.zip(state.express);
        let pandas = (!state.imports_plotly)
            .then_some(state.backend.first.zip(state.pandas))
            .flatten();
        if express.is_none() && graph.is_none() && pandas.is_none() && state.pandas_tints.is_empty()
        {
            return;
        }
        let Some(facts) = checker.facts() else { return };
        let provider = facts.provider();
        if provider.is_shadowed("plotly") {
            return;
        }
        let effects = collect_imported_side_effects(provider.db(), provider.program_file());
        if effects.status != ImportWalkStatus::Complete {
            return;
        }
        // Require both a consistent file-wide choice and a definite runtime
        // backend. Imports or conditional settings can leave the latter unknown.
        if !state.backend.conflict && effects.pandas_plotting_backend.is_plotly() {
            for diagnostic in state.pandas_tints {
                checker.emit(diagnostic);
            }
        } else if !state.imports_plotly {
            return;
        }
        if effects.plotly_global_template.may_be_set() {
            return;
        }
        let mut receiver = None;
        let candidate = if effects.plotly_express_template.may_be_set() {
            graph
        } else if let Some((range, draw)) = pandas {
            receiver = draw.receiver;
            let proof = TypeEvidence::matched_with(
                vec![],
                Some("pandas.options.plotting.backend".into()),
                Some("Pandas selects the Plotly backend".into()),
            );
            Some((range, Evidence::new(range, Fact::Type(proof))))
        } else {
            express.or(graph)
        };
        let Some((range, mut proof)) = candidate else {
            return;
        };
        let Fact::Type(evidence) = &mut proof.fact else {
            return;
        };
        let note = evidence.note.get_or_insert_default();
        if !note.is_empty() {
            note.push_str(". ");
        }
        note.push_str("No applicable template found in the module or its imports");
        let mut diagnostic = checker.diagnostic(&RULE, range,
            "Plotly uses its tinted default grid here. Choose a template or set plotly.io.templates.default once.");
        diagnostic.evidence.push(proof);
        diagnostic.evidence.extend(receiver);
        checker.emit(diagnostic);
    }
}
