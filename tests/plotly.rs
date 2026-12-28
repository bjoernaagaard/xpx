use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::RuleSet;

const IMPORTS: &str = "\
import numpy as np
import pandas as pd
import plotly.express as px
import plotly.graph_objects as go
";

fn check(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[format!("plotly/{rule}")], &[]).expect("known rule");
    let result = xpx::check_source(source, Path::new("sample.py"), &rules);
    assert!(result.syntax_error.is_none(), "{source}");
    result.diagnostics
}

/// The text that the rule marks in `code`, below the usual imports.
fn marked(rule: &str, code: &str) -> Vec<String> {
    let source = format!("{IMPORTS}{code}");
    check(rule, &source)
        .iter()
        .map(|d| source[d.range].to_owned())
        .collect()
}

fn message(rule: &str, code: &str) -> String {
    let diagnostics = check(rule, &format!("{IMPORTS}{code}"));
    assert_eq!(diagnostics.len(), 1, "{code}");
    diagnostics[0].message.clone()
}

/// Apply the unsafe fixes to a whole file, after a check that none is safe.
fn fixed_file(rule: &str, source: &str) -> String {
    let diagnostics = check(rule, source);
    assert!(!diagnostics.is_empty(), "no report: {source}");
    assert_eq!(apply_fixes(source, &diagnostics, false).1, 0, "{source}");
    apply_fixes(source, &diagnostics, true).0
}

/// Check that the rule reports each `before` and that its unsafe fix gives `after`.
fn assert_fixes(rule: &str, cases: &[(&str, &str)]) {
    for (before, after) in cases {
        let fixed = fixed_file(rule, &format!("{IMPORTS}{before}"));
        assert_eq!(fixed, format!("{IMPORTS}{after}"), "{before}");
        assert!(check(rule, &fixed).is_empty(), "reported again: {after}");
    }
}

fn assert_unfixed(rule: &str, cases: &[&str]) {
    for code in cases {
        let diagnostics = check(rule, &format!("{IMPORTS}{code}"));
        assert_eq!(diagnostics.len(), 1, "{code}");
        assert!(diagnostics[0].fix.is_none(), "{code}");
    }
}

fn assert_clean(rule: &str, cases: &[&str]) {
    for code in cases {
        assert!(marked(rule, code).is_empty(), "{code}");
    }
}

#[test]
fn plotly_modules_by_other_names() {
    for (import, call) in [
        ("import plotly.express as ex", "ex.line(d, x='gdpPercap')"),
        (
            "import plotly.express",
            "plotly.express.line(d, x='gdpPercap')",
        ),
        (
            "from plotly import express",
            "express.line(d, x='gdpPercap')",
        ),
        (
            "from plotly import express as ex",
            "ex.line(d, x='gdpPercap')",
        ),
    ] {
        let source = format!("{import}\nfig = {call}\n");
        assert_eq!(
            check("axis-title-column-name", &source).len(),
            1,
            "{source}"
        );
    }
    for source in [
        "import plotly.io\nimport altair as px\nfig = px.line(d, x='gdpPercap')\n",
        "import plotly.express as px\nclass px: ...\nfig = px.line(d, x='gdpPercap')\n",
        "import plotly.express as px\ndef f(px):\n    return px.line(d, x='gdpPercap')\n",
        "from plotly.express import line\nfig = line(d, x='gdpPercap')\n",
        "import plotly.express as px\nfig = px.data.line(x='gdpPercap')\n",
    ] {
        assert!(
            check("axis-title-column-name", source).is_empty(),
            "{source}"
        );
    }
}

#[test]
fn pandas_plots_with_the_plotly_backend() {
    const OPTION: &str = "pd.options.plotting.backend = 'plotly'\n";
    for (setup, plot, reports) in [
        (OPTION, "df.plot.line(x='gdpPercap')", 1),
        (
            "pd.set_option('plotting.backend', 'plotly')\n",
            "df.plot.line(x='gdpPercap')",
            1,
        ),
        // By position, x is where `px.line` takes the data frame.
        (OPTION, "df.plot.line('day', y='gdpPercap')", 0),
        (OPTION, "df.line(x='gdpPercap')", 0),
        ("", "df.plot.line(x='gdpPercap')", 0),
        (
            "pd.options.plotting.backend = 'matplotlib'\n",
            "df.plot.line(x='gdpPercap')",
            0,
        ),
        (
            "pd.options.plotting.backend = 'plotly'\npd.set_option('plotting.backend', name)\n",
            "df.plot.line(x='gdpPercap')",
            0,
        ),
        (
            "pd.options.plotting.backend = 'plotly'\ndf.plot(backend='matplotlib')\n",
            "df.plot.line(x='gdpPercap')",
            0,
        ),
    ] {
        let code = format!("{setup}fig = {plot}\n");
        assert_eq!(
            marked("axis-title-column-name", &code).len(),
            reports,
            "{code}"
        );
    }
}

#[test]
fn axis_title_column_name() {
    const RULE: &str = "axis-title-column-name";
    let example = "fig = px.scatter(df, x=\"gdpPercap\", y=\"lifeExp\")";
    assert_unfixed(RULE, &[example]);
    let text = message(RULE, example);
    assert!(
        text.starts_with("x=\"gdpPercap\" puts the column name gdpPercap on"),
        "{text}"
    );
    assert!(
        text.ends_with("labels={\"gdpPercap\": \"...\"} in the same call."),
        "{text}"
    );
    assert!(message(RULE, "px.box(df, x='day', y='total_bill')").starts_with("y=\"total_bill\""));
    assert_unfixed(
        RULE,
        &[
            "px.bar(df, x='a_1')",
            "px.bar(df, x='my lifeExp')",
            "px.bar(df, x='gdpPercap')\nxaxis = 1\nprint('yaxis', yaxis2)",
        ],
    );
    assert_clean(
        RULE,
        &[
            "px.scatter(df, x='gdpPercap', labels={'gdpPercap': 'GDP per person'})",
            "px.scatter(df, x='day', y='GDP', color='gdpPercap')",
            "px.scatter(df, x='_a', y='a_')",
            "px.scatter(df, x='a__b', y='1_a')",
            "px.scatter(df, x='IDNumber')",
            "px.scatter(df, x=['gdpPercap'], y=column)",
            "px.scatter(df, x=f'gdp_{year}')",
            "px.scatter(df, x='gdpPercap', **options)",
            "px.pie(df, x='gdpPercap')",
            "go.Scatter(x='gdpPercap')",
        ],
    );
    for later in [
        "fig.update_xaxes(tickangle=0)",
        "fig.update_layout(xaxis_title='GDP')",
        "fig.update_layout(yaxis2_title_text='GDP')",
        "fig.update_layout(xaxis = dict(title='GDP'))",
        "fig.update_layout(xaxis3={'title': 'GDP'})",
        "fig.update_layout({'yaxis' : options})",
        "fig.for_each_yaxis(rename)",
        "fig.layout.xaxis.title.text = 'GDP'",
    ] {
        assert_clean(
            RULE,
            &[&format!("fig = px.line(d, x='gdpPercap')\n{later}")],
        );
    }
}

#[test]
fn box_plot_ink() {
    const RULE: &str = "box-plot-ink";
    assert_fixes(
        RULE,
        &[
            (
                "fig = px.box(df, y=V)",
                "fig = px.box(df, y=V, points=False).update_traces(fillcolor=\"rgba(0,0,0,0)\", line_width=1)",
            ),
            (
                "go.Figure(go.Box(\n    x=V,  # hours\n))",
                "go.Figure(go.Box(\n    x=V, boxpoints=False, fillcolor=\"rgba(0,0,0,0)\", line_width=1,  # hours\n))",
            ),
        ],
    );
    assert_clean(
        RULE,
        &[
            "px.box(x=names, y=V)",
            "px.box(df)",
            "px.box(y=V, color=c)",
            "px.box(y=V, facet_col_wrap=2)",
            "go.Box(y=V, line_width=1)",
            "go.Box(y=V, marker_color='red')",
            "go.Box(y=V, quartilemethod='linear')",
            "go.Box(y=V, **options)",
            "px.box(*rows, y=V)",
            "go.Violin(y=V)",
        ],
    );
    assert_eq!(marked(RULE, "go.Box(y=V, color=c)").len(), 1);
}

#[test]
fn gauge_indicator() {
    const RULE: &str = "gauge-indicator";
    assert_fixes(
        RULE,
        &[
            (
                "fig = go.Figure(go.Indicator(mode=\"gauge+number\", value=270, gauge=dict(axis=dict(range=[0, 500]))))",
                "fig = go.Figure(go.Indicator(mode=\"gauge+number\", value=270, gauge=dict(axis=dict(range=[0, 500])), gauge_shape=\"bullet\"))",
            ),
            (
                "go.Indicator(mode='gauge', gauge_shape='angular', value=1)",
                "go.Indicator(mode='gauge', gauge_shape=\"bullet\", value=1)",
            ),
        ],
    );
    assert_unfixed(RULE, &["go.Indicator(mode='gauge', **options)"]);
    assert_clean(
        RULE,
        &[
            "go.Indicator(value=1, gauge=dict(axis=axis))",
            "go.Indicator(mode='number+delta', value=1)",
            "go.Indicator(mode=mode, value=1)",
            "go.Indicator(mode='number+gauge', gauge={'shape': 'bullet'})",
        ],
    );
}
