use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use xpx::config::Config;
use xpx::diagnostic::apply_fixes;
use xpx::registry::{Pack, RuleSet, all_rules};

const FEATURES: &str = include_str!("fixtures/curated/samples/feature-engineering/features.py");
const TRAIN: &str = include_str!("fixtures/curated/samples/feature-engineering/train.py");
const FAULTS: &str = include_str!("fixtures/curated/samples/time-series/faults.py");
const ORDERED: &str = include_str!("fixtures/curated/samples/time-series/chronological.py");
const FRAME: &str = "import pandas as pd\ndf = pd.DataFrame({'unique_id':['a','a','b'],'ds':[1,3,1],'y':[0,2,3],'promo':[1,0,1]})\n";
const ROLL: &str = r#"
[workflow]
source = "price"
target = "day_ahead_price"
prediction_cutoff = "11:00 UTC"
prior_only = true
group_keys = ["zone"]
"#;
const MANIFEST: &str = r#"{
"target":"day_ahead_price","prediction_cutoff":"11:00 UTC before delivery",
"development":{"snapshot":"demo"},"inputs":{"price":"Published price"},"baseline":["hour"],
"features":[{"id":"historical_price","node":"historical_price","name":"Historical price",
"owner":"features.py","kind":"feature","column":"historical_price",
"rolling":{"source":"price","group_keys":["zone"],"prior_only":true}}]}
"#;

fn check(code: &str, select: &str, config: &str) -> Vec<&'static str> {
    let config = Config::parse_xpx_toml(config, Path::new(""), None).expect("valid workflow");
    let rules = RuleSet::from_selectors(
        &select
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>(),
        &[],
    )
    .expect("rules");
    let result = xpx::check_source_with_config(code, Path::new("features.py"), &rules, &config);
    assert!(result.syntax_error.is_none(), "{code}");
    let mut names = result
        .diagnostics
        .iter()
        .filter(|d| d.rule.pack.meta().opt_in)
        .map(|d| d.rule.name)
        .collect::<Vec<_>>();
    names.sort_unstable();
    names
}

#[test]
fn workflow_packs_are_dormant_by_default() {
    let rules = RuleSet::default();
    for pack in [Pack::FeatureEngineering, Pack::TimeSeries] {
        assert!(pack.meta().opt_in);
        assert!(!rules.enabled_packs().contains(pack));
        assert!(
            all_rules()
                .iter()
                .filter(|r| r.pack == pack)
                .all(|rule| !rules.is_enabled(rule))
        );
    }
    for source in [FEATURES, TRAIN, FAULTS, ORDERED] {
        assert_eq!(check(source, "", ""), [] as [&str; 0]);
    }
    assert_eq!(check(FEATURES, "feature-engineering", ""), [] as [&str; 0]);
    assert_eq!(check(ORDERED, "time-series", ""), [] as [&str; 0]);
    assert_eq!(
        check(TRAIN, "feature-engineering", ""),
        ["target-encoder-before-outer-cv"]
    );
    assert_eq!(
        check(FAULTS, "time-series", ""),
        [
            "mape-on-intermittent",
            "missing-future-exog",
            "random-time-split",
            "ungrouped-lag",
            "ungrouped-lag"
        ]
    );
    assert_eq!(
        check(FAULTS, "time-series/random-time-split", ""),
        ["random-time-split"]
    );
}

#[test]
fn rolling_requires_the_declared_input_and_a_trailing_reduction() {
    assert_eq!(
        check(FEATURES, "", ROLL),
        ["rolling-crosses-groups", "rolling-includes-current"]
    );
    let rule = "feature-engineering/rolling-includes-current";
    for expression in [
        "frame['price'].rolling(3,closed='left').mean()",
        "frame['price'].rolling(3,closed='neither').sum()",
        "frame['price'].shift(1).rolling(3).mean()",
        "frame['price'].rolling(3,center=True).mean()",
        "frame['price'].rolling(3)",
        "frame['price'].rolling(3).custom()",
        "frame['other'].rolling(3).mean()",
        "frame['price'].rolling(3,**kw).mean()",
        "frame['price'].rolling(3,closed=unknown).mean()",
        "unknown(frame)['price'].rolling(3).mean()",
        "frame['price'].shift(n).rolling(3).mean()",
    ] {
        let code = format!("def f(frame):\n    return {expression}");
        assert!(check(&code, rule, ROLL).is_empty(), "{code}");
    }
    for setup in [
        "alias=frame",
        "mutate(frame)",
        "frame=other",
        "frame['price']=values",
    ] {
        let code =
            format!("def f(frame):\n    {setup}\n    return frame['price'].rolling(5).mean()");
        assert!(
            check(&code, "feature-engineering", ROLL).is_empty(),
            "{code}"
        );
    }
    let code = "def f(frame):\n    return frame['price'].rolling(5).mean()";
    assert_eq!(
        check(code, rule, &ROLL.replace("true", "false")),
        [] as [&str; 0]
    );
    assert_eq!(check(code, rule, ROLL), ["rolling-includes-current"]);
}

#[test]
fn target_encoder_requires_resolved_cv_with_matching_target() {
    let imports = "from sklearn.preprocessing import TargetEncoder as TE\nfrom sklearn.model_selection import cross_validate as cv, GridSearchCV\n";
    let rule = "feature-engineering/target-encoder-before-outer-cv";
    for body in [
        "z=TE().fit_transform(X,y)\n    return cv(model,z,y)",
        "z=TE().fit(X,y).transform(X)\n    return GridSearchCV(model,{}).fit(z,y)",
        "return cv(model,TE().fit_transform(X,y),y)",
        "e=TE()\n    e.fit(X,y)\n    z=e.transform(X)\n    return cv(model,z,y)",
    ] {
        let source = format!("{imports}def run(X,y,model):\n    {body}");
        assert_eq!(
            check(&source, rule, ""),
            ["target-encoder-before-outer-cv"],
            "{source}"
        );
    }
    for body in [
        "return cv(model,TE().fit_transform(X,other),y)",
        "return cv(model,TE().transform(X),y)",
        "return cv(model,TE().fit(X,y).transform(test),y)",
        "return cv(model,other.fit_transform(X,y),y)",
        "return cv(model,TE().fit_transform(X,y),y,**kw)",
        "return other(model,TE().fit_transform(X,y),y)",
        "z=TE().fit_transform(X,y)\n    mutate(z)\n    return cv(model,z,y)",
        "e=TE()\n    alias=e\n    return cv(model,e.fit_transform(X,y),y)",
        "TE=other\n    return cv(model,TE().fit_transform(X,y),y)",
    ] {
        let source = format!("{imports}def run(X,y,model):\n    {body}");
        assert!(check(&source, rule, "").is_empty(), "{source}");
    }
}

#[test]
fn gap_lags_need_row_count_and_gaps_in_one_series() {
    let rule = "time-series/gap-unsafe-lag";
    for call in [
        "shift(2)",
        "diff()",
        "pct_change(periods=1)",
        "rolling(2)",
        "ewm(span=2)",
    ] {
        assert_eq!(
            check(&format!("{FRAME}df['y'].{call}"), rule, ""),
            ["gap-unsafe-lag"],
            "{call}"
        );
    }
    for call in [
        "shift(2,freq='D')",
        "diff(**kw)",
        "rolling('1D')",
        "ewm(times=t)",
        "shift(n)",
        "asfreq('D').shift(1)",
        "resample('D').sum().rolling(2)",
    ] {
        assert!(
            check(&format!("{FRAME}df['y'].{call}"), rule, "").is_empty(),
            "{call}"
        );
    }
    assert_eq!(
        check(
            &format!("{FRAME}df['y'].shift(1)").replace("1,3,1", "1,2,1"),
            rule,
            ""
        ),
        [] as [&str; 0]
    );
    let polars = FRAME
        .replace("pandas as pd", "polars as pl")
        .replace("pd.", "pl.");
    assert_eq!(
        check(
            &format!("{polars}df.select(pl.col('y').rolling_mean(2))"),
            rule,
            ""
        ),
        ["gap-unsafe-lag"]
    );
}

#[test]
fn time_checks_reject_unproven_and_mutated_inputs() {
    for setup in [
        "alias=df",
        "df=other()",
        "df.drop(inplace=True)",
        "change(df)",
        "df['y']=unknown",
        "df.loc[:, 'y']=0",
    ] {
        let code = format!("{FRAME}{setup}\ndf['y'].shift(1)");
        assert!(check(&code, "time-series", "").is_empty(), "{code}");
    }
    for expr in [
        "df.groupby('unique_id')['y'].shift(1, freq='D')",
        "df['y'].shift(**kw)",
        "other['y'].shift(1)",
        "other.predict(h=1)",
        "mape(df)",
        "train_test_split(df)",
        "df.sample(frac=unknown)",
    ] {
        assert!(
            check(&format!("{FRAME}{expr}"), "time-series", "").is_empty(),
            "{expr}"
        );
    }
    for change in [
        ("model.fit(train, static_features=[])", "model.fit(train)"),
        ("model.predict(h=2)", "model.predict(h=2, X_df=future)"),
        ("model.predict(h=2)", "model.predict(h=2, **kw)"),
        ("model.fit(", "alias=model\nmodel.fit("),
        (", \"promo\": [1, 0, 0]", ""),
    ] {
        assert!(
            check(
                &FAULTS.replace(change.0, change.1),
                "time-series/missing-future-exog",
                ""
            )
            .is_empty(),
            "{change:?}"
        );
    }
    let eval = format!(
        "{FRAME}from utilsforecast.evaluation import evaluate\nfrom utilsforecast.losses import mape\nevaluate(df, metrics=[mape])"
    );
    assert_eq!(check(&eval, "time-series", ""), ["mape-on-intermittent"]);
    assert_eq!(
        check(&eval.replace("[0,2,3]", "[1,2,3]"), "time-series", ""),
        [] as [&str; 0]
    );
}

#[test]
fn unsafe_edits_rewrite_only_the_affected_expressions() {
    for (source, rule, expected) in [
        (
            FEATURES,
            "feature-engineering/rolling-includes-current",
            "frame[\"price\"].shift(1).rolling(24)",
        ),
        (
            TRAIN,
            "feature-engineering/target-encoder-before-outer-cv",
            "cross_val_score(make_pipeline(TargetEncoder(), model), X, y)",
        ),
        (
            FAULTS,
            "time-series/random-time-split",
            "train_test_split(observations, random_state=0, shuffle=False)",
        ),
    ] {
        let config = Config::parse_xpx_toml(ROLL, Path::new(""), None).expect("config");
        let rules = RuleSet::from_selectors(&[rule.to_string()], &[]).expect("rules");
        let result =
            xpx::check_source_with_config(source, Path::new("features.py"), &rules, &config);
        let (fixed, count) = apply_fixes(source, &result.diagnostics, true);
        assert_eq!(count, 1);
        assert!(
            fixed.matches(expected).count() > source.matches(expected).count(),
            "{fixed}"
        );
    }
}

fn cli(dir: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_xpx"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("xpx");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("UTF-8")
}

#[test]
fn rules_exposes_opt_in_in_both_formats() {
    for (pack, count) in [("feature-engineering", 3), ("time-series", 5)] {
        let text = cli(Path::new("."), &["rules", "--pack", pack]);
        assert_eq!(text.matches("[opt-in]").count(), count);
        let json = cli(
            Path::new("."),
            &["rules", "--pack", pack, "--format", "json"],
        );
        let items: Vec<Value> = serde_json::from_str(&json).expect("rules JSON");
        assert_eq!(items.len(), count);
        assert!(items.iter().all(|item| item["opt_in"] == true));
    }
}

#[test]
fn config_and_manifest_discovery_respect_select_and_ignore() {
    let dir = std::env::temp_dir().join(format!("xpx-workflows-{}", std::process::id()));
    fs::create_dir_all(dir.join("nested")).expect("project");
    for (name, src) in [
        ("features.py", FEATURES),
        ("nested/features.py", FEATURES),
        ("train.py", TRAIN),
        ("faults.py", FAULTS),
    ] {
        fs::write(dir.join(name), src).expect("fixture");
    }
    let check_cli = |path: &str, options: &[&str]| {
        let mut args = vec!["check", path, "--exit-zero", "--format", "concise"];
        args.extend_from_slice(options);
        cli(&dir, &args)
    };
    fs::write(dir.join("feature-engineering.json"), MANIFEST).expect("manifest");
    assert!(check_cli("features.py", &[]).contains("rolling-crosses-groups"));
    assert!(!check_cli("nested/features.py", &[]).contains("feature-engineering/"));
    assert!(!check_cli("features.py", &["--no-config"]).contains("feature-engineering/"));
    assert!(
        !check_cli("features.py", &["--select", "time-series"]).contains("feature-engineering/")
    );
    assert!(
        check_cli("train.py", &[]).contains("feature-engineering/target-encoder-before-outer-cv")
    );
    let one = check_cli("features.py", &["--ignore", "rolling-crosses-groups"]);
    assert!(!one.contains("rolling-crosses-groups") && one.contains("rolling-includes-current"));
    assert!(!check_cli("faults.py", &[]).contains("time-series/"));
    let pyproject = dir.join("pyproject.toml");
    fs::write(
        &pyproject,
        "[tool.xpx]\nignore=['random-time-split']\n[tool.xpx.workflow]\ntime-series=true",
    )
    .expect("config");
    let output = check_cli("faults.py", &[]);
    assert!(
        output.contains("time-series/missing-future-exog")
            && !output.contains("time-series/random-time-split"),
        "{output}"
    );
    assert!(!check_cli("faults.py", &["--ignore", "time-series"]).contains("time-series/"));
    fs::write(
        &pyproject,
        "[tool.xpx]\nselect=['time-series/random-time-split']",
    )
    .expect("select");
    let output = check_cli("faults.py", &[]);
    assert!(
        output.contains("time-series/random-time-split") && !output.contains("missing-future-exog")
    );
    assert!(
        check_cli(
            "faults.py",
            &["--select", "time-series", "--ignore", "random-time-split"]
        )
        .contains("missing-future-exog")
    );
    fs::write(&pyproject, "[tool.xpx]\nselect=[]").expect("empty select");
    assert!(!check_cli("features.py", &[]).contains("feature-engineering/"));
    fs::write(dir.join("feature-engineering.json"), "{").expect("invalid manifest");
    assert!(Config::discover(std::slice::from_ref(&dir)).is_err());
    fs::remove_dir_all(dir).expect("cleanup");
}

#[test]
fn grouped_prior_only_windows_still_need_a_shift() {
    let source = "def history(frame):\n    return frame.groupby('zone')['price'].transform(lambda s: s.rolling(4).mean())";
    assert_eq!(
        check(source, "feature-engineering", ROLL),
        ["rolling-includes-current"]
    );
    let shifted = source.replace("s.rolling", "s.shift(1).rolling");
    assert_eq!(
        check(&shifted, "feature-engineering", ROLL),
        [] as [&str; 0]
    );
}

#[test]
fn time_checks_track_real_consumers_and_reject_patched_imports() {
    for splitter in ["KFold", "ShuffleSplit"] {
        let code = format!(
            "{FRAME}from sklearn.model_selection import {splitter} as Split\nSplit().split(df)"
        );
        assert_eq!(check(&code, "time-series", ""), ["random-time-split"]);
        assert_eq!(
            check(
                &code.replace("split(df)", "split(other)"),
                "time-series",
                ""
            ),
            [] as [&str; 0]
        );
    }
    for code in [
        format!("{FRAME}df['y'].shift(1)").replace("df =", "pd.DataFrame = other\ndf ="),
        format!(
            "{FRAME}import sklearn.model_selection as ms\nms.train_test_split = other\nms.train_test_split(df)"
        ),
        format!("{FRAME}df['unknown'].shift(1)"),
        format!("{FRAME}df['y'].shift(n)"),
        format!(
            "{FRAME}from sklearn.model_selection import train_test_split as split\nsplit(df, shuffle=dynamic)"
        ),
        format!(
            "{FRAME}from sklearn.model_selection import train_test_split as split\nsplit(df, **options)"
        ),
        format!(
            "{FRAME}from mlforecast import MLForecast\nm = MLForecast(models=[],freq=1,lags=[1])\nm.fit(df.sort_values(['unique_id','ds']))"
        ),
    ] {
        assert!(check(&code, "time-series", "").is_empty(), "{code}");
    }
}

#[test]
fn workflow_metadata_and_file_ignores_are_scoped() {
    let config = r#"[per-file-ignores]
"features.py"=["rolling-crosses-groups"]
[[workflow.features]]
owner="features.py"
node="historical_price"
rolling={source="price", prior-only=true, group-keys=["zone"]}"#;
    assert_eq!(check(FEATURES, "", config), ["rolling-includes-current"]);
    for key in ["historical_price", "features.py", "price"] {
        assert!(
            check(FEATURES, "", &config.replace(key, "other")).is_empty(),
            "{key}"
        );
    }
    let train = TRAIN.replace("from sklearn.pipeline import make_pipeline\n", "");
    let rules = RuleSet::from_selectors(&["feature-engineering".to_owned()], &[]).expect("known");
    let result = xpx::check_source(&train, Path::new("train.py"), &rules);
    let (fixed, count) = apply_fixes(&train, &result.diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("from sklearn.pipeline import make_pipeline"));
    assert!(
        xpx::check_source(&fixed, Path::new("train.py"), &rules)
            .syntax_error
            .is_none()
    );
}

#[test]
fn forecast_requires_future_rows_only_with_proven_dynamic_columns() {
    let code = format!(
        "{FRAME}from statsforecast import StatsForecast\nsf=StatsForecast(models=[],freq=1)\nsf.forecast(h=2,df=df)"
    );
    let rule = "time-series/missing-future-exog";
    assert_eq!(check(&code, rule, ""), ["missing-future-exog"]);
    for arg in ["X_df=future", "time_col=key", "**options"] {
        assert!(
            check(&code.replace("df=df)", &format!("df=df,{arg})")), rule, "").is_empty(),
            "{arg}"
        );
    }
}

#[test]
fn forward_split_edit_reuses_the_existing_import() {
    let code = format!(
        "{FRAME}from sklearn.model_selection import KFold, TimeSeriesSplit\nfolds=KFold(4,shuffle=True).split(df)"
    );
    let rules = RuleSet::from_selectors(&["time-series".to_owned()], &[]).expect("known");
    let result = xpx::check_source(&code, Path::new("split.py"), &rules);
    assert_eq!(apply_fixes(&code, &result.diagnostics, false).1, 0);
    let (fixed, count) = apply_fixes(&code, &result.diagnostics, true);
    assert_eq!(count, 1);
    assert!(
        fixed.contains("TimeSeriesSplit(n_splits=4).split(df)"),
        "{fixed}"
    );
    let after = xpx::check_source(&fixed, Path::new("split.py"), &rules);
    assert!(after.syntax_error.is_none() && after.diagnostics.is_empty());
}

#[test]
fn grouping_does_not_close_calendar_gaps() {
    let grouped = format!("{FRAME}df.groupby('unique_id')['y'].shift(1)");
    assert_eq!(check(&grouped, "time-series", ""), ["gap-unsafe-lag"]);
    let pandas = format!("{FRAME}df['y'].rolling_mean(2)");
    assert_eq!(check(&pandas, "time-series", ""), [] as [&str; 0]);
    let changed=TRAIN.replace("return cross_val_score(model, TargetEncoder().fit_transform(X, y), y)",
        "z = TargetEncoder().fit_transform(X, y)\n    y[:] = 0\n    return cross_val_score(model, z, y)");
    assert_eq!(check(&changed, "feature-engineering", ""), [] as [&str; 0]);
}
