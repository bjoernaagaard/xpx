use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/plot-without-plotly-backend",
    name: "plot-without-plotly-backend",
    pack: Pack::Pandas,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Choose a Plotly backend for compatible pandas plots.",
};

#[cfg(feature = "typed")]
pub(crate) use typed::{PlotState, check, check_attribute, check_stmt, finish};

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::diagnostic::Evidence;
    use crate::rules::pandas::{Receiver, is_pandas_function, lists_every_argument};
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{ExprAttribute, ExprCall, Stmt};
    use ruff_text_size::{Ranged, TextRange};

    use crate::types::module_effects::option_call_backend;
    use crate::types::{ImportWalkStatus, PandasPlottingBackend, collect_imported_side_effects};

    #[derive(Default)]
    pub(crate) struct PlotState {
        import: Option<(TextRange, bool)>,
        plot: Option<Evidence>,
        incompatible: bool,
    }

    pub fn check_stmt(checker: &mut Checker<'_>, stmt: &Stmt) {
        let mut pandas = false;
        let mut pd = false;
        match stmt {
            Stmt::Import(s) => {
                for alias in &s.names {
                    let root = alias.name.split('.').next();
                    if matches!(root, Some("matplotlib" | "seaborn")) {
                        checker.pandas_plots.incompatible = true;
                    }
                    pandas |= root == Some("pandas");
                    pd |= s.names.len() == 1
                        && alias.name.as_str() == "pandas"
                        && alias.asname.as_deref() == Some("pd");
                }
            }
            Stmt::ImportFrom(s) if s.level == 0 => {
                let root = s.module.as_deref().and_then(|m| m.split('.').next());
                if matches!(root, Some("matplotlib" | "seaborn")) {
                    checker.pandas_plots.incompatible = true;
                }
                pandas = root == Some("pandas");
            }
            _ => {}
        }
        if pandas && checker.semantic().current_statement_parent().is_none() {
            checker
                .pandas_plots
                .import
                .get_or_insert((stmt.range(), pd));
        }
    }

    pub fn check_attribute(checker: &mut Checker<'_>, attr: &ExprAttribute) {
        if (attr.attr.as_str() == "backend"
            && attr.ctx.is_store()
            && attr
                .value
                .as_attribute_expr()
                .is_some_and(|a| a.attr.as_str() == "plotting"))
            || (matches!(attr.attr.as_str(), "pie" | "hexbin" | "density" | "kde")
                && attr
                    .value
                    .as_attribute_expr()
                    .is_some_and(|a| a.attr.as_str() == "plot"))
        {
            checker.pandas_plots.incompatible = true;
        }
    }

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
        if checker.pandas_plots.incompatible {
            return;
        }
        if is_pandas_function(checker, &call.func, "set_option")
            && option_call_backend(call, false).is_some()
        {
            checker.pandas_plots.incompatible = true;
            return;
        }
        let Some(method) = call.func.as_attribute_expr() else {
            return;
        };
        if method.attr.as_str() == "plot" {
            checker.pandas_plots.incompatible = true;
            return;
        }
        let Some(accessor) = method
            .value
            .as_attribute_expr()
            .filter(|a| a.attr.as_str() == "plot")
        else {
            return;
        };
        let standalone = match checker.semantic().current_statement() {
            Stmt::Return(r) => r.value.as_ref().is_some_and(|v| v.range() == call.range()),
            Stmt::Expr(e) => e.value.range() == call.range(),
            _ => false,
        };
        if !standalone
            || !matches!(
                method.attr.as_str(),
                "bar" | "barh" | "line" | "hist" | "box" | "scatter" | "area"
            )
            || !lists_every_argument(&call.arguments)
            || call.arguments.args.len() > 2
            || !call
                .arguments
                .keywords
                .iter()
                .all(|kw| matches!(kw.arg.as_deref(), Some("x" | "y" | "title")))
        {
            checker.pandas_plots.incompatible = true;
            return;
        }
        if let Some(proof) =
            Receiver::infer(checker, &accessor.value).filter(Receiver::frame_or_series)
        {
            checker.pandas_plots.plot.get_or_insert(proof.evidence);
        } else {
            checker.pandas_plots.incompatible = true;
        }
    }

    pub fn finish(checker: &mut Checker<'_>) {
        let state = std::mem::take(&mut checker.pandas_plots);
        let (Some((import, pd)), Some(plot), Some(facts)) =
            (state.import, state.plot, checker.facts())
        else {
            return;
        };
        if state.incompatible {
            return;
        }
        let provider = facts.provider();
        let effects = collect_imported_side_effects(provider.db(), provider.program_file());
        if effects.status != ImportWalkStatus::Complete
            || effects.pandas_plotting_backend != PandasPlottingBackend::Unset
        {
            return;
        }
        let fix = pd.then(|| {
            let newline = checker.stylist().line_ending().as_str();
            Fix::unsafe_edit(Edit::insertion(
                format!("{newline}pd.options.plotting.backend = \"plotly\""),
                import.end(),
            ))
        });
        let mut diagnostic = checker.diagnostic(
            &RULE,
            import,
            "These plots use the default matplotlib backend. Set pd.options.plotting.backend = \"plotly\" once.",
        );
        diagnostic.evidence.push(plot);
        diagnostic.fix = fix;
        checker.emit(diagnostic);
    }
}
