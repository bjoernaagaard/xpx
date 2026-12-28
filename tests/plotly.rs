use std::path::Path;

use xpx::diagnostic::{Diagnostic, apply_fixes};
use xpx::registry::{RuleSet, Severity};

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

#[test]
fn marker_size_diameter_on_traces() {
    const RULE: &str = "marker-size-diameter";
    let example = "fig = go.Figure(go.Scatter(x=df[\"area\"], y=df[\"rain\"], mode=\"markers\", marker=dict(size=df[\"pop\"])))";
    assert_unfixed(RULE, &[example]);
    assert!(message(RULE, example).starts_with("plotly reads df[\"pop\"] as the diameter"));
    assert_unfixed(
        RULE,
        &[
            "go.Scattergl(x=df.a, marker={'size': df.people / 3})",
            "go.Scatter(x=df.a, marker_size=df.loc[:, 'people'])",
            "go.Splom(a=df.a, marker_size=df.groupby('k').sum()['people'])",
            "go.Scatter(x=np.log(df.a), marker=go.scatter.Marker(size=df.people.abs()))",
            "go.Scatter(x=df.a, marker_size=df.people, marker_sizemode='diameter')",
            "go.Scatter(x=df.a, marker=dict(size=df.people, sizemode=\"diameter\"))",
        ],
    );
    let after = "go.Scatter(x=df[\"area\"], marker=dict(size=df[\"pop\"], sizemode=\"area\", sizeref=sizeref))";
    assert_clean(
        RULE,
        &[
            after,
            "go.Bar(x=df.a, marker_size=df.people)",
            "go.Scatter(x=other.a, marker_size=df.people)",
            "go.Scatter(x=df.a, text=df.a, marker_size=12)",
            "go.Scatter(x=df.a, marker_size=df.mean())",
            "go.Scatter(x=df.a, marker_size=df.index)",
            "go.Scatter(x=df.a, marker_size=[df.people[0]])",
            "go.Scatter(x=df.a, marker_size=df['people'] if big else 9)",
            "go.Scatter(x=df.a, marker_size=df['people'].map(sizes))",
            "go.Scatter(x=df.a, marker_size=np.log1p(df['people']))",
            "go.Scatter(x=df.a, marker_size=df['Marker_Size'])",
            "go.Scatter(x=df.a, marker_size=df.loc[:, 'size'])",
            "go.Scatter(x=df.a, marker_size=df['people'], **options)",
            "go.Scatter(x=df.a, marker_size=df['people'])\nfig.update_traces(marker_sizemode=mode)",
            "go.Scatter(x=df.a, marker_size=df['people'])\nsizemode = 'diameter'",
            "go.Scatter(x=df.a, marker_size=df['people'])\nf(sizemode='diameter' if a else 'area')",
        ],
    );
    // A comment sets no size mode.
    assert_eq!(
        marked(
            RULE,
            "go.Scatter(x=df.a, marker_size=df.people)  # no sizemode"
        )
        .len(),
        1
    );
}

#[test]
fn marker_size_diameter_on_px_figures() {
    const RULE: &str = "marker-size-diameter";
    let bubbles = "fig = px.scatter(df, x='a', y='b', size='pop')\n";
    for (before, after) in [
        (
            "fig.update_traces(marker_sizemode=\"diameter\")",
            "fig.update_traces()",
        ),
        (
            "fig.update_traces(marker=dict(opacity=1, sizemode='diameter'))",
            "fig.update_traces(marker=dict(opacity=1))",
        ),
        (
            "fig.update_traces(marker={'sizemode': 'diameter'})",
            "fig.update_traces(marker={})",
        ),
        (
            "fig.update_traces(marker={'sizemode': 'diameter', 'opacity': 1})",
            "fig.update_traces(marker={'opacity': 1})",
        ),
        (
            "fig.update_traces({'marker': {'opacity': 1, 'sizemode': 'diameter',}})",
            "fig.update_traces({'marker': {'opacity': 1,}})",
        ),
    ] {
        assert_fixes(
            RULE,
            &[(&format!("{bubbles}{before}"), &format!("{bubbles}{after}"))],
        );
    }
    assert_eq!(
        marked(
            RULE,
            &format!("{bubbles}fig.update_traces(marker={{'sizemode': 'diameter'}})")
        ),
        ["'sizemode': 'diameter'"]
    );
    assert_unfixed(
        RULE,
        &[&format!(
            "{bubbles}fig.update_traces(marker={{\n    # wide\n    'sizemode': 'diameter',\n}})"
        )],
    );
    assert_clean(
        RULE,
        &[
            "fig = px.scatter(df, x='a')\nfig.update_traces(marker_sizemode='diameter')",
            "fig = px.scatter(df, size='pop')\nfig.update_traces(marker_sizemode='area')",
            "fig = px.scatter(df, size='pop')\nfig.update_layout(sizemode='diameter')",
            "fig = px.bar(df, size='pop')\nfig.update_traces(marker_sizemode='diameter')",
        ],
    );
}

#[test]
fn mercator_choropleth() {
    const RULE: &str = "mercator-choropleth";
    assert_fixes(
        RULE,
        &[
            (
                "fig = px.choropleth(df, locations=\"iso_alpha\", color=\"lifeExp\", projection=\"mercator\")",
                "fig = px.choropleth(df, locations=\"iso_alpha\", color=\"lifeExp\", projection=\"eckert4\")",
            ),
            (
                "px.choropleth(df, projection='equirectangular')",
                "px.choropleth(df, projection=\"eckert4\")",
            ),
            (
                "px.choropleth(\n    df,\n    color='lifeExp',\n)",
                "px.choropleth(\n    df,\n    color='lifeExp', projection=\"eckert4\",\n)",
            ),
        ],
    );
    assert!(message(RULE, "px.choropleth(df)").starts_with("px.choropleth sets no projection"));
    assert!(
        message(RULE, "px.choropleth(df, projection='mercator')")
            .starts_with("projection='mercator' stretches")
    );
    assert_unfixed(RULE, &["px.choropleth(df, **options)"]);
    assert_clean(
        RULE,
        &[
            "px.choropleth(df, projection='albers usa')",
            "px.choropleth(df, projection=name)",
            "px.choropleth(df).update_geos(projection_type='eckert4')",
            "px.scatter_geo(df, projection='mercator')",
        ],
    );
}

#[test]
fn pattern_fill() {
    const RULE: &str = "pattern-fill";
    assert_fixes(
        RULE,
        &[
            (
                "fig = px.bar(df, x=\"day\", y=\"tip\", pattern_shape=\"shop\")",
                "fig = px.bar(df, x=\"day\", y=\"tip\")",
            ),
            (
                "go.Pie(marker_pattern_shape=['', '/'], values=V)",
                "go.Pie(values=V)",
            ),
            ("go.Scatter(x=X, fillpattern_shape='x')", "go.Scatter(x=X)"),
        ],
    );
    for (code, start) in [
        (
            "px.area(df, pattern_shape='shop')",
            "pattern_shape='shop' tells",
        ),
        (
            "go.Bar(marker_pattern_shape='/')",
            "The pattern shape '/' fills the marks",
        ),
        (
            "go.Scatter(fillpattern={'shape': 'x'})",
            "The fill pattern 'x' fills the area",
        ),
        (
            "go.Bar(marker={'pattern': {'shape': ['x']}})",
            "The pattern shape ['x'] fills",
        ),
    ] {
        assert!(message(RULE, code).starts_with(start), "{code}");
    }
    assert_unfixed(
        RULE,
        &[
            "go.Bar(marker=dict(pattern=dict(shape='/')))",
            "go.Bar(marker_pattern=dict(shape='/'))",
            "go.Bar({'marker': {'pattern': {'shape': '/'}}})",
            "go.Bar(marker=go.bar.Marker(pattern={'shape': '/'}))",
            "go.Bar(marker_pattern_shape='', marker=dict(pattern=dict(shape='/')))",
            "go.Scatter(fillpattern=dict(shape='x'))",
        ],
    );
    assert_clean(
        RULE,
        &[
            "px.bar(df, pattern_shape=column)",
            "px.line(df, pattern_shape='shop')",
            "go.Bar(marker_pattern_shape='')",
            "go.Bar(marker_pattern_shape=['', ''])",
            "go.Bar(marker=dict(line=dict(shape='/')))",
            "go.Bar(marker=dict(pattern=dict(shape='')))",
            "go.Scatter(line=dict(shape='hv'), fillpattern=dict(size=3))",
            "go.Scatter(marker_pattern_shape='/')",
        ],
    );
}

#[test]
fn polar_bar_area() {
    const RULE: &str = "polar-bar-area";
    assert_fixes(
        RULE,
        &[
            (
                "fig = px.bar_polar(wind, r=\"hours\", theta=\"direction\")",
                "fig = px.bar(wind, y=\"hours\", x=\"direction\")",
            ),
            (
                "px.bar_polar(wind, r='hours', color='c', range_r=[0, 9], log_r=False)",
                "px.bar(wind, y='hours', color='c', range_y=[0, 9], log_y=False)",
            ),
            (
                "go.Barpolar(r=[1, 2], theta0=0, dtheta=90, marker=dict(color='red'))",
                "go.Bar(y=[1, 2], x0=0, dx=90, marker=dict(color='red'))",
            ),
        ],
    );
    assert_unfixed(
        RULE,
        &[
            "px.bar_polar(wind, 'hours', 'direction')",
            "px.bar_polar(*rows)",
            "px.bar_polar(wind, r='hours', start_angle=0)",
            "px.bar_polar(wind, r='hours', **options)",
            "go.Barpolar({'r': [1, 2]})",
            "go.Barpolar(r=[1, 2], subplot='polar2')",
            "go.Barpolar(r=[1, 2], hovertemplate='%{r}')",
        ],
    );
    assert_clean(RULE, &["px.scatter_polar(wind)", "go.Scatterpolar(r=r)"]);
}

#[test]
fn redundant_color() {
    const RULE: &str = "redundant-color";
    assert_fixes(
        RULE,
        &[
            (
                "fig = px.bar(df, x=\"day\", y=\"tip\", color=\"day\")",
                "fig = px.bar(df, x=\"day\", y=\"tip\")",
            ),
            (
                "px.bar(\n    df,  # tips\n    x='day',\n    color='tip',\n    y=\"tip\",\n)",
                "px.bar(\n    df,  # tips\n    x='day',\n    y=\"tip\",\n)",
            ),
            (
                "go.Bar(x=names, y=df['sales'], marker_color=df[\"sales\"])",
                "go.Bar(x=names, y=df['sales'])",
            ),
        ],
    );
    assert!(
        message(RULE, "px.bar(df, x='a', y='b', color='b')")
            .starts_with("color='b' repeats the column that y already shows")
    );
    let text = message(RULE, "go.Bar(x=n, y=v, marker={'color': v})");
    assert!(
        text.starts_with(
            "The marker color v repeats the values or categories used for coordinate y."
        ),
        "{text}"
    );
    assert_unfixed(
        RULE,
        &[
            "go.Bar(x=n, y=v, marker=dict(color=v))",
            "go.Bar(x=['red'], y=v, marker={'color': ['red']})",
            "go.Bar(\n    x=n,  # names\n    y=v,\n    marker_color=v,\n)",
        ],
    );
    assert_clean(
        RULE,
        &[
            "px.bar(df, x='day', y='tip', color='shop')",
            "px.bar(df, x=column, color=column)",
            "px.pie(df, x='day', color='day')",
            "go.Bar(x='red', y=v, marker_color='red')",
            "go.Bar(x=1, y=v, marker_color=1)",
            "go.Bar(x=n, y=v, marker_color=v, **options)",
            "go.Scatter(x=n, y=v, marker_color=v)",
        ],
    );
}

#[test]
fn sunburst_as_pie() {
    const RULE: &str = "sunburst-as-pie";
    assert_fixes(
        RULE,
        &[
            (
                "fig = px.sunburst(df, path=[\"region\", \"shop\"], values=\"sales\")",
                "fig = px.treemap(df, path=[\"region\", \"shop\"], values=\"sales\")",
            ),
            (
                "px.sunburst(df, path=['day'])",
                "px.treemap(df, path=['day'])",
            ),
            (
                "go.Sunburst(labels=l, parents=p, values=v)",
                "go.Treemap(labels=l, parents=p, values=v)",
            ),
        ],
    );
    assert_unfixed(
        RULE,
        &[
            "go.Sunburst(values=v, rotation=90)",
            "go.Sunburst(values=v, insidetextorientation='radial')",
            "go.Sunburst(values=v, leaf=dict(opacity=1))",
            "go.Sunburst(values=v, leaf_opacity=1)",
        ],
    );
    assert_clean(
        RULE,
        &[
            "go.Sunburst(labels=l, parents=p)",
            "go.Sunburst(labels=l, path=p)",
            "px.sunburst(df, names='n', parents='p')",
            "px.treemap(df, path=['day'], values='v')",
        ],
    );
}

#[test]
fn table_for_small_data() {
    const RULE: &str = "table-for-small-data";
    assert_fixes(
        RULE,
        &[
            (
                "fig = px.bar(x=[\"north\", \"south\"], y=[41.3, 37.8])",
                "fig = go.Figure(go.Table(header=dict(values=[\"x\", \"y\"]), cells=dict(values=[[\"north\", \"south\"], [41.3, 37.8]])))",
            ),
            (
                "go.Figure(data=[go.Bar(x=(3, -5), y=names, orientation='h')])",
                "go.Figure(data=[go.Table(header=dict(values=[\"y\", \"x\"]), cells=dict(values=[names, (3, -5)]))])",
            ),
            (
                "go.FigureWidget(go.Pie(values=[3, 1]))",
                "go.FigureWidget(go.Table(header=dict(values=[\"values\"]), cells=dict(values=[[3, 1]])))",
            ),
        ],
    );
    assert!(message(RULE, "px.bar(y=[1, 2])").starts_with("This bar chart shows [1, 2], a few"));
    assert!(message(RULE, "px.pie(values=(1, 2))").starts_with("This pie shows (1, 2), a few"));
    assert_unfixed(
        RULE,
        &[
            "px.bar(df, x='shop', y=[1, 2])",
            "px.bar(x='shop', y=[1, 2])",
            "px.bar(x=names, y=[1, 2], title='Sales')",
            "px.bar(\n    x=names,  # shops\n    y=[1, 2],\n)",
        ],
    );
    assert_clean(
        RULE,
        &[
            "px.bar(x=[1, 2], y=names)",
            "px.bar(x=names, y=[1, 2], orientation='h')",
            "px.bar(y=[1, None])",
            "px.bar(y=[])",
            "px.bar(y=[1j])",
            "px.bar(y=[1] * 3)",
            "px.bar(y=[1, 2], text=[1, 2])",
            "px.bar(y=[1, 2], **options)",
            "px.bar(y=[1, 2]).update_traces(textposition='outside')",
            "go.Bar(y=[1, 2])",
            "fig.add_trace(go.Bar(y=[1, 2]))",
            "go.Figure([go.Bar(y=[1, 2]), go.Bar(y=[3, 4])])",
            "go.Figure(layout=go.Bar(y=[1, 2]))",
        ],
    );
    let numbers = |count: usize| format!("px.bar(y=[{}])", vec!["7"; count].join(", "));
    assert_eq!(marked(RULE, &numbers(20)).len(), 1);
    assert_clean(RULE, &[&numbers(21)]);
}

#[test]
fn table_for_small_data_imports_graph_objects() {
    const RULE: &str = "table-for-small-data";
    let table = "go.Figure(go.Table(header=dict(values=[\"y\"]), cells=dict(values=[[1, 2]])))";
    assert_eq!(
        fixed_file(RULE, "import plotly.express as px\n\npx.bar(y=[1, 2])\n"),
        format!("import plotly.express as px\nimport plotly.graph_objects as go\n\n{table}\n")
    );
    let imported = "import plotly.express as px\nfrom plotly import graph_objects as go\n";
    assert_eq!(
        fixed_file(RULE, &format!("{imported}px.bar(y=[1, 2])\n")),
        format!("{imported}{table}\n")
    );
    let taken = check(
        RULE,
        "import plotly.express as px\ngo = True\npx.bar(y=[1, 2])\n",
    );
    assert_eq!(taken.len(), 1);
    assert!(taken[0].fix.is_none());
}

#[test]
fn three_d_without_z() {
    const RULE: &str = "three-d-for-two-d";
    assert_fixes(
        RULE,
        &[
            (
                "fig = px.scatter_3d(df, x=\"area\", y=\"rain\")",
                "fig = px.scatter(df, x=\"area\", y=\"rain\")",
            ),
            (
                "px.line_3d(df, x='area', y='rain')",
                "px.line(df, x='area', y='rain')",
            ),
            (
                "go.Scatter3d(x=a, y=b, mode='markers')",
                "go.Scatter(x=a, y=b, mode='markers')",
            ),
        ],
    );
    assert_unfixed(
        RULE,
        &[
            "px.scatter_3d(df, x='a', y='b', range_z=[0, 1])",
            "go.Scatter3d(x=a, y=b, scene='scene2')",
            "go.Scatter3d(x=a, y=b, projection_x_show=True)",
        ],
    );
    assert_clean(
        RULE,
        &[
            "px.scatter_3d(df, 'a', 'b', 'c')",
            "px.scatter_3d(df, x='a', y='b', z='c')",
            "px.scatter_3d(df, x='a')",
            "px.scatter_3d(df, x='a', y='b', **options)",
            "t = go.Scatter3d(x=a, y=b)\nt.z = c",
            "t = go.Scatter3d(x=a, y=b)\nt['z'] = c",
            "t = go.Scatter3d(x=a, y=b)\nt.update(z=c)",
        ],
    );
    // Reading z sets nothing.
    assert_eq!(
        marked(RULE, "go.Scatter3d(x=a, y=b)\nprint(p.z, z=1)").len(),
        1
    );
}

#[test]
fn three_d_with_a_constant_axis() {
    const RULE: &str = "three-d-for-two-d";
    assert_fixes(
        RULE,
        &[
            (
                "flat = go.Figure(go.Scatter3d(x=df[\"area\"], y=df[\"rain\"], z=np.zeros(len(df)), mode=\"markers\"))",
                "flat = go.Figure(go.Scatter(x=df[\"area\"], y=df[\"rain\"], mode=\"markers\"))",
            ),
            (
                "px.scatter_3d(df, z=n * [0.5], x='a', y='b')",
                "px.scatter(df, x='a', y='b')",
            ),
        ],
    );
    assert_unfixed(
        RULE,
        &[
            "go.Scatter3d(x=np.ones(3), y=b, z=c)",
            "go.Scatter3d(x=[c] * 3, y=b, z=[0] * 3)",
            "go.Scatter3d(x=a, y=b, z=np.full(3, 1), scene='scene2')",
            "go.Scatter3d(x=a, y=b, z=np.zeros_like(a), **options)",
            "px.scatter_3d(df, 'a', y='b', z=[0] * 3)",
            "go.Scatter3d(y=b, z=[0] * 3)",
        ],
    );
    assert_clean(
        RULE,
        &[
            "go.Scatter3d(x=a, y=b, z=[level] * 3)",
            "go.Scatter3d(x=a, y=b, z=[0, 1] * 3)",
            "go.Scatter3d(x=a, y=b, z=[0] + c)",
            "go.Scatter3d(x=a, y=b, z=np.arange(3))",
            "go.Scatter3d(x=a, y=b, z=torch.zeros(3))",
        ],
    );
    let severity = |code: &str| check(RULE, &format!("{IMPORTS}{code}"))[0].severity;
    assert_eq!(
        severity("go.Scatter3d(x=a, y=b, z=[0] * 3)"),
        Severity::Warning
    );
    assert_eq!(severity("go.Scatter3d(x=a, y=b)"), Severity::Error);
    assert!(
        message(RULE, "go.Scatter3d(x=[1] * 3, y=b, z=c)").starts_with("x=[1] * 3 is the same")
    );
}

#[test]
fn audit9c_plotly_regressions() {
    // P0-1: pandas-only file activating Pack::Plotly via pd.options.plotting.backend or bare set_option.
    let pd_only = "import pandas as pd\npd.options.plotting.backend = 'plotly'\ndf.plot.bar_polar(r='hours', theta='day')\n";
    assert_eq!(check("polar-bar-area", pd_only).len(), 1);
    let bare_set_opt = "from pandas import set_option\nset_option('plotting.backend', 'plotly')\ndf.plot.bar_polar(r='hours', theta='day')\n";
    assert_eq!(check("polar-bar-area", bare_set_opt).len(), 1);

    // P0-2: nested update_traces does not double-fire.
    let nested = format!(
        "{IMPORTS}fig = px.scatter(df, x='a', y='b', size='c')\nfig.update_traces(selector=other.update_traces(marker_sizemode='diameter'))\n"
    );
    assert_eq!(check("marker-size-diameter", &nested).len(), 1);

    // P1-1: late `import plotly.graph_objects as go` in module scope withholds table fix.
    let late_go = "import plotly.express as px\nfig = px.bar(x=['a'], y=[1])\nimport plotly.graph_objects as go\n";
    let late_diags = check("table-for-small-data", late_go);
    assert_eq!(late_diags.len(), 1);
    assert!(late_diags[0].fix.is_none());

    // P1-2: comment inside dict entry withholds marker-size-diameter fix.
    let dict_comment = format!(
        "{IMPORTS}fig = px.scatter(df, x='a', y='b', size='c')\nfig.update_traces(marker={{\"sizemode\":  # keep\n    \"diameter\", \"opacity\": 1}})\n"
    );
    let dc_diags = check("marker-size-diameter", &dict_comment);
    assert_eq!(dc_diags.len(), 1);
    assert!(dc_diags[0].fix.is_none());

    // P1-3: comments in gauge_shape (preserved outside value, withheld inside value) and mercator projection.
    let gauge_paren_comment = format!(
        "{IMPORTS}go.Indicator(mode='gauge', gauge_shape=(\n    # keep\n    'angular'\n))\n"
    );
    let gp_diags = check("gauge-indicator", &gauge_paren_comment);
    let (gp_fixed, _) = xpx::diagnostic::apply_fixes(&gauge_paren_comment, &gp_diags, true);
    assert!(gp_fixed.contains("# keep") && gp_fixed.contains("\"bullet\""));
    let gauge_inner_comment =
        format!("{IMPORTS}go.Indicator(mode='gauge', gauge_shape=('ang'  # keep\n 'ular'))\n");
    assert!(
        check("gauge-indicator", &gauge_inner_comment)[0]
            .fix
            .is_none()
    );
    let merc_comment =
        format!("{IMPORTS}px.choropleth(df, projection=('mer'  # note\n 'cator'))\n");
    assert!(check("mercator-choropleth", &merc_comment)[0].fix.is_none());

    // P1-4: duplicate destination keyword in polar-bar-area withholds fix.
    let dup_kw = format!("{IMPORTS}px.bar_polar(df, r='hours', y='other')\n");
    let dup_diags = check("polar-bar-area", &dup_kw);
    assert_eq!(dup_diags.len(), 1);
    assert!(dup_diags[0].fix.is_none());

    // P1-5: parenthesized yield in table-for-small-data keeps valid Python; shadowed dict withholds fix.
    let yield_src = format!("{IMPORTS}def g():\n    return px.bar(x=(yield), y=[1, 2])\n");
    let y_diags = check("table-for-small-data", &yield_src);
    assert_eq!(y_diags.len(), 1);
    let (y_fixed, _) = xpx::diagnostic::apply_fixes(&yield_src, &y_diags, true);
    assert!(
        ruff_python_parser::parse_module(&y_fixed).is_ok(),
        "{y_fixed}"
    );
    let shadowed_dict = format!("{IMPORTS}def f(dict):\n    return px.bar(x=['a'], y=[1])\n");
    assert!(
        check("table-for-small-data", &shadowed_dict)[0]
            .fix
            .is_none()
    );
}
