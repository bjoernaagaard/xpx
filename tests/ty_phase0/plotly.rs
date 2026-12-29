use std::process::Command;

use super::super::TempWorkspace;
use super::{apply_fixes, findings};
use xpx::diagnostic::Fact;
use xpx::registry::Severity;

const IMPORTS: &str = "import plotly.express as px\nimport plotly.graph_objects as go\nfrom plotly.subplots import make_subplots\n";

/// Exercise the public selection, spans, evidence, edit eligibility and reparsed result together.
fn cases(rule: &str, code: &str, expected: &[(&str, Option<&str>)]) {
    let source = format!("{IMPORTS}{code}\n");
    let diagnostics = findings(rule, &source);
    assert_eq!(diagnostics.len(), expected.len(), "{rule}: {diagnostics:?}");
    assert_eq!(apply_fixes(&source, &diagnostics, false).1, 0);
    for (diagnostic, (span, changed)) in diagnostics.iter().zip(expected) {
        assert_eq!(&source[diagnostic.range], *span, "{diagnostic:?}");
        let severity = match rule {
            "plotly/area-axis-without-zero"
            | "plotly/bar-axis-without-zero"
            | "plotly/rainbow-colorscale"
            | "plotly/pie-chart" => Severity::Warning,
            _ => Severity::Info,
        };
        assert_eq!(diagnostic.severity, severity);
        assert_eq!(
            diagnostic.fix.is_some(),
            changed.is_some(),
            "{diagnostic:?}"
        );
        if let Some(after) = changed {
            let (fixed, count) = apply_fixes(&source, std::slice::from_ref(diagnostic), true);
            assert_eq!(count, 1, "{diagnostic:?}");
            assert!(fixed.contains(after), "{fixed} missing {after}");
            for comment in source
                .lines()
                .filter_map(|line| line.split_once("# keep").map(|(_, s)| s))
            {
                assert!(fixed.contains(&format!("# keep{comment}")), "{fixed}");
            }
            assert!(
                findings(rule, &fixed).len() < diagnostics.len(),
                "{rule}: {fixed}"
            );
        }
    }
}

#[test]
fn titles_and_grid_keep_html_escapes_and_neighboring_options() {
    cases(
        "plotly/all-caps-title",
        r"
px.line(title='<b>RIVER SALES</b>\nBY STORE', labels={'x': 'TOTAL COST'})
go.Layout(title={'text':'ANNUAL REPORT'})
go.Figure({'data':[], 'layout':{'title':'SALES BY REGION'}})
go.bar.Marker(colorbar=dict(title='TOTAL SALES'))
go.heatmap.ColorBar(title='GROSS MARGIN')
make_subplots(subplot_titles=['NORTH ZONE', 'Sales by region'])
px.scatter(title='GDP USD', labels={'COLUMN HEADER':'Total'})
",
        &[
            (
                "'<b>RIVER SALES</b>\\nBY STORE'",
                Some("'<b>River sales</b>\\nby store'"),
            ),
            ("'TOTAL COST'", Some("'Total cost'")),
            ("'ANNUAL REPORT'", Some("'Annual report'")),
            ("'SALES BY REGION'", Some("'Sales by region'")),
            ("'TOTAL SALES'", Some("'Total sales'")),
            ("'GROSS MARGIN'", Some("'Gross margin'")),
            ("'NORTH ZONE'", Some("'North zone'")),
        ],
    );
    cases(
        "plotly/explicit-grid",
        r"
go.layout.XAxis(showgrid=True)
go.FigureWidget().add_histogram().update_layout(yaxis3_gridcolor='RGB(0, 0, 0)')
go.Figure().add_heatmap().update_xaxes(showgrid=True,gridwidth=2)
go.Layout(yaxis={'gridcolor':'black','showgrid':False})
",
        &[
            ("True", Some("showgrid=False")),
            ("'RGB(0, 0, 0)'", Some("yaxis3_gridcolor=\"#eee\"")),
        ],
    );
    cases(
        "plotly/boxed-axis-frame",
        r"
go.Layout(yaxis2={'mirror':'ticks','showline':True})
go.FigureWidget().update_yaxes(showline=True, mirror=True, # keep axis note
)
go.layout.YAxis(mirror='all')
go.Layout(xaxis={'showline':True, 'mirror':(True)})
go.Layout(xaxis={('mirror'):True, 'showline':True})
",
        &[
            ("'mirror':'ticks'", Some("{'showline':True}")),
            ("mirror=True", Some("showline=True, # keep axis note")),
            ("'mirror':(True)", Some("xaxis={'showline':True}")),
            ("('mirror'):True", Some("xaxis={ 'showline':True}")),
        ],
    );
}

#[test]
fn tick_angle_variants_and_non_axis_settings() {
    cases(
        "plotly/rotated-tick-labels",
        r"
f=go.FigureWidget().add_scattersmith()
f.update_yaxes(tickangle=-45, title='value')
f.update_layout(xaxis_tickangle=90)
go.Layout(yaxis_tickangle=30.0)
go.Layout(yaxis12_tickangle=60)
go.Figure(layout={'xaxis':{'tickangle':270}})
go.Layout(xaxis=dict(tickangle=180), yaxis_tickangle=-360.0)
go.Heatmap(colorbar=dict(tickangle=90))
go.Figure().update_legends().update_layout({'xaxis':{'tickangle':45}})
f.for_each_shape(fn).update_xaxes(tickangle=+30)
f.update_xaxes(tickangle=not 1)
f.update_yaxes(tickangle=~0)
",
        &[
            ("tickangle=-45", Some("update_yaxes(title='value')")),
            ("xaxis_tickangle=90", Some("update_layout()")),
            ("yaxis_tickangle=30.0", Some("go.Layout()")),
            ("yaxis12_tickangle=60", None),
            ("'tickangle':270", None),
            ("'tickangle':45", None),
            ("tickangle=+30", Some("for_each_shape(fn).update_xaxes()")),
        ],
    );
}

#[test]
fn animation_variants_keep_frames_distinct_from_copies() {
    cases(
        "plotly/animation-frame",
        r"
px.scatter(animation_frame='year', # keep frame
)
px.bar(animation_frame='day',facet_col='place')
px.line_3d(animation_frame='t')
f=go.FigureWidget(frames=[go.Frame()])
f.frames = steps
f.update(frames=steps)
f.frames = original.frames
f.update(frames=[])
px.scatter(animation_frame=None)
",
        &[
            (
                "px.scatter(animation_frame='year', # keep frame\n)",
                Some("facet_col='year', facet_col_wrap=4, # keep frame"),
            ),
            ("px.bar(animation_frame='day',facet_col='place')", None),
            ("px.line_3d(animation_frame='t')", None),
            ("frames=[go.Frame()]", None),
            ("f.frames = steps", None),
            ("frames=steps", None),
        ],
    );
}

#[test]
fn value_axis_requires_the_right_trace_and_reaching_definition() {
    cases(
        "plotly/bar-axis-without-zero",
        r"
px.histogram(x='x',range_y=[3,9])
px.bar(orientation='h',range_x=[20,100])
px.bar().update_layout(yaxis={'range':[80, # keep upper
100]})
f=go.FigureWidget()
f.add_traces([go.Bar(y=[95])])
f.update_yaxes(range=[91,105])
f=go.FigureWidget()
f.update_yaxes(range=[93,100])
go.Figure(go.Bar(),layout=dict(yaxis=go.layout.YAxis(range=[5,10])))
px.bar(range_y=[1,100])
px.bar(base=4,range_y=[8,10])
px.bar(range_y=[10,20],**options)
def zoom():
    bars=go.Figure()
    bars.add_trace(go.Bar())
    if flag:
        for i in rows:
            bars.update_yaxes(range=[90,100])
        bars=go.Figure()
        bars.update_yaxes(range=[90,101])
import pandas as pd
pd.options.plotting.backend='plotly'
df=pd.DataFrame()
df.plot.bar(x='year',y='sold').update_layout(title='Sales').update_yaxes(range=[85,105])
df.plot.hist(x='year',range_y=[6,20])
",
        &[
            ("[3,9]", Some("[0,9]")),
            ("[20,100]", Some("[0,100]")),
            ("[80, # keep upper\n100]", Some("[0, # keep upper")),
            ("[91,105]", Some("[0,105]")),
            ("[5,10]", Some("[0,10]")),
            ("[90,100]", Some("[0,100]")),
            ("[85,105]", Some("[0,105]")),
            ("[6,20]", Some("[0,20]")),
        ],
    );
    cases(
        "plotly/area-axis-without-zero",
        r"
px.area(range_y=[45,99])
go.FigureWidget(go.Scattergl(fill='tozeroy')).add_scatter().update_yaxes(range=[30,60])
px.area(orientation='h',range_y=[5,7])
go.Figure(go.Scatter(fill='tonexty')).update_yaxes(range=[7,8])
",
        &[("[45,99]", Some("[0,99]")), ("[30,60]", Some("[0,60]"))],
    );
}

#[test]
fn subplot_scales_and_dual_axis_recipe() {
    cases(
        "plotly/dual-y-axis",
        r"
f=make_subplots(specs=[[dict(secondary_y=True)]])
f.add_trace(go.Bar(),secondary_y=False)
f.add_trace(go.Bar(),secondary_y=True) # keep trace
go.Layout(yaxis2={'overlaying':'y3'})
go.Figure().update_layout({'yaxis2':{'overlaying':'y'}})
make_subplots(specs=[[{'secondary_y':True}]]*2)
make_subplots(specs=[[dict(secondary_y=True)] for _ in range(n)])
make_subplots(specs=(({'secondary_y':True},),))
go.layout.YAxis(overlaying='x')
go.Layout(yaxis2=go.layout.YAxis(overlaying='y'))
go.Figure().update_layout(yaxis2=dict(overlaying='y',matches='y'))
",
        &[
            ("secondary_y=True", Some("row=2, col=1) # keep trace")),
            ("'overlaying':'y3'", None),
            ("'overlaying':'y'", None),
            ("'secondary_y':True", None),
            ("secondary_y=True", None),
            ("'secondary_y':True", None),
            ("overlaying='y'", None),
        ],
    );
    cases(
        "plotly/free-facet-scales",
        r"
px.bar(facet_row='region').update_xaxes(matches=None, title='age')
px.bar().update_xaxes(matches=None)
",
        &[(
            "px.bar(facet_row='region').update_xaxes(matches=None, title='age')",
            Some("update_xaxes(title='age')"),
        )],
    );
    cases(
        "plotly/free-facet-scales",
        r"
from plotly.tools import make_subplots as panels
f=panels(cols=3)
for i, frame in enumerate(parts):
    f.add_trace(go.Scatter(y=frame['mass']),1,i+1)
    f.add_trace(go.Bar(y=frame['values']),1,i+1)
    f.add_trace(go.Bar(y=frame['mass']),1,2)
",
        &[("f.add_trace(go.Scatter(y=frame['mass']),1,i+1)", None)],
    );
}

#[test]
fn trace_interpolation_and_spectrum_scales() {
    cases(
        "plotly/heatmap-smoothing",
        r"
go.Histogram2d(zsmooth='best')
go.Image(source=png,zsmooth='fast')
go.Figure().add_histogram2d().update_traces(zsmooth='best')
go.Image(zsmooth='fast')
go.Histogram2d(zsmooth='fast')
go.Figure().update_traces(zsmooth='fast')
",
        &[
            ("'best'", Some("go.Histogram2d(zsmooth=False)")),
            ("'fast'", Some("source=png,zsmooth=False")),
            ("'best'", Some("update_traces(zsmooth=False)")),
        ],
    );
    cases(
        "plotly/spline-line",
        r"
px.line_ternary(line_shape='spline')
go.Scattercarpet(line={'shape':'spline'})
go.Scattersmith(line=dict(shape='spline'))
go.Scattergl(line_shape='spline')
px.scatter(line_shape='spline')
",
        &[
            ("'spline'", Some("line_shape=\"linear\"")),
            ("'spline'", Some("'shape':\"linear\"")),
            ("'spline'", Some("shape=\"linear\"")),
        ],
    );
    cases(
        "plotly/rainbow-colorscale",
        r"
px.defaults.color_continuous_scale=r'Jet_r'
go.Layout(colorscale_sequential='rainbow')
go.FigureWidget().update_layout(coloraxis={'colorscale':'TURBO'})
px.imshow(color_continuous_scale=px.colors.cyclical.HSV_r)
px.scatter(color_discrete_sequence=px.colors.sequential.Jet)
go.Figure(data=[{'type':'heatmap','colorscale':'Jet'}])
go.Figure((dict(type='heatmap',colorscale='Rainbow'),))
go.Figure().add_trace(dict(type='heatmap',colorscale='Turbo'))
go.Scatter(marker=go.scatter.Marker(colorscale='Jet'))
go.layout.Coloraxis(colorscale='HSV')
go.Histogram2dContour(colorscale='Jet')
go.Cone(colorscale='Rainbow')
def shadow(go):
    go.scatter.Marker(colorscale='Jet')
",
        &[
            ("r'Jet_r'", Some("r'Viridis_r'")),
            ("'rainbow'", Some("sequential='Viridis'")),
            ("'TURBO'", Some("'colorscale':'Viridis'")),
            (
                "px.colors.cyclical.HSV_r",
                Some("px.colors.sequential.Viridis_r"),
            ),
            ("'Jet'", Some("'colorscale':'Viridis'")),
            ("'Rainbow'", Some("colorscale='Viridis'")),
            ("'Turbo'", Some("colorscale='Viridis'")),
            ("'Jet'", Some("Marker(colorscale='Viridis'")),
            ("'HSV'", Some("Coloraxis(colorscale='Viridis'")),
            ("'Jet'", Some("Histogram2dContour(colorscale='Viridis'")),
            ("'Rainbow'", Some("Cone(colorscale='Viridis'")),
        ],
    );
}

#[test]
fn legend_groups_and_pie_fallback() {
    cases(
        "plotly/legend-instead-of-labels",
        r"
go.Figure([go.Scatter(name='a',y=[1]),go.Scatter(name='b',y=[2])])
f=go.FigureWidget()
f.add_trace(go.Scatter(name='a',y=[1,2]))
f.add_trace(go.Scatter(name='b',y=[2,3],mode='lines'))
px.line(color='group')
px.line(y=['a'])
",
        &[
            (
                "go.Figure([go.Scatter(name='a',y=[1]),go.Scatter(name='b',y=[2])])",
                Some("text=['a']"),
            ),
            (
                "f.add_trace(go.Scatter(name='a',y=[1,2]))",
                Some("text=[\"\", 'b']"),
            ),
            ("px.line(color='group')", None),
        ],
    );
    cases(
        "plotly/pie-chart",
        r"
px.pie(names=names,values=values)
px.pie(df,names='region',values='sales',facet_col='year')
",
        &[
            (
                "px.pie(names=names,values=values)",
                Some("px.bar(y=names,x=values, orientation=\"h\")"),
            ),
            (
                "px.pie(df,names='region',values='sales',facet_col='year')",
                Some("px.bar(df,y='region',x='sales'"),
            ),
        ],
    );
    cases(
        "plotly/pie-chart",
        r"
cells=make_subplots(specs=[[{'type':'domain'}]])
cells.add_trace(go.Pie(labels=a,values=b),row=1,col=1)
cells.add_traces([go.Pie(labels=c,values=d)],rows=[1],cols=[1])
f=go.Figure()
f.add_trace(go.Pie(labels=e,values=f),1,1)
f.add_trace(go.Pie(labels=g,values=h))
def unknown(fig):
    fig.add_trace(go.Pie(labels=i,values=j))
",
        &[
            ("go.Pie(labels=a,values=b)", None),
            ("go.Pie(labels=c,values=d)", None),
            ("go.Pie(labels=e,values=f)", None),
            ("go.Pie(labels=g,values=h)", Some("go.Bar(y=g,x=h,")),
            ("go.Pie(labels=i,values=j)", None),
        ],
    );
    let source = format!(
        "{IMPORTS}def draw(f):\n    f.add_traces([go.Pie(),go.Pie()])\ngo.Figure([go.Pie(),go.Pie()])\n"
    );
    let hits = findings("plotly/pie-chart", &source);
    assert_eq!(hits.len(), 4);
    for (i, d) in hits.iter().enumerate() {
        assert_eq!(d.message.contains("one of several"), i >= 2);
        assert_eq!(d.evidence.len(), if i >= 2 { 2 } else { 1 });
    }
}

#[test]
fn caller_proof_rejects_mixed_shapes_unknowns_and_shadowing() {
    let source = format!(
        "{IMPORTS}{}",
        r"
def cut(f):
    f.update_yaxes(range=[6,9])
def mixed(f):
    f.update_yaxes(range=[6,9])
def shadow(px, go, unknown):
    px.bar(range_y=[6,9])
    go.Figure(go.Bar(),layout_yaxis_range=[6,9])
    unknown.update_yaxes(range=[6,9])
cut(px.bar())
mixed(px.bar())
mixed(px.area())
"
    );
    let hits = findings("plotly/bar-axis-without-zero", &source);
    assert_eq!(hits.len(), 1);
    let evidence = &hits[0].evidence[0];
    assert_eq!(&source[evidence.range], "f");
    let Fact::Type(fact) = &evidence.fact else {
        panic!("expected a type proof")
    };
    assert!(fact.note.as_deref().is_some_and(|s| s.contains("caller")));
}

#[test]
fn figure_proof_accepts_both_identities_but_no_other_union_arms() {
    let source = format!(
        "{IMPORTS}{}",
        r"
def both(fig: go.Figure | go.FigureWidget):
    fig.update_xaxes(showgrid=True)
def inferred(fig):
    fig.update_xaxes(showgrid=True)
inferred(go.Figure())
inferred(go.FigureWidget())
def other(fig: go.Figure | int):
    fig.update_xaxes(showgrid=True)
def uncertain(fig: go.Figure | Missing):
    fig.update_xaxes(showgrid=True)
def mixed(fig):
    fig.update_xaxes(showgrid=True)
mixed(go.Figure())
mixed(object())
"
    );
    let hits = findings("plotly/explicit-grid", &source);
    assert_eq!(hits.len(), 2, "{hits:?}");
    for d in hits {
        let Fact::Type(fact) = &d.evidence[0].fact else {
            panic!("expected figure evidence")
        };
        let mut names: Vec<_> = fact.matched_fqns.iter().map(|f| f.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["Figure", "FigureWidget"]);
    }
}

#[test]
fn plotly_json_is_identical_across_worker_counts() {
    let project = TempWorkspace::new("plotly");
    project.write(
        "factory.py",
        "import plotly.graph_objs as go\ndef chart(): return go.FigureWidget().add_box()\n",
    );
    for path in ["one.py", "two.py", "three.py"] {
        project.write(
            path,
            "import plotly\nfrom factory import chart\nchart().update_xaxes(tickangle=45)\n",
        );
    }
    let run = |jobs: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_xpx"))
            .current_dir(project.path())
            .args([
                "check",
                "--select",
                "plotly/rotated-tick-labels",
                "--format",
                "json",
                "--jobs",
                jobs,
                ".",
            ])
            .output()
            .expect("check");
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let json: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).expect("JSON");
        assert_eq!(json.len(), 3);
        assert_eq!(json[0]["evidence"][0]["kind"], "type");
        assert_eq!(
            json[0]["evidence"][0]["matched_fqns"][0]["name"],
            "FigureWidget"
        );
        output.stdout
    };
    assert_eq!(run("1"), run("4"));
}
