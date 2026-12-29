use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use xpx::config::Config;
use xpx::diagnostic::apply_fixes;
use xpx::registry::{Pack, RuleSet, all_rules};

const FEATURES: &str = include_str!("../fixtures/curated/samples/feature-engineering/features.py");
const TRAIN: &str = include_str!("../fixtures/curated/samples/feature-engineering/train.py");
const FAULTS: &str = include_str!("../fixtures/curated/samples/time-series/faults.py");
const ORDERED: &str = include_str!("../fixtures/curated/samples/time-series/chronological.py");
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
        ["missing-future-exog", "random-time-split", "ungrouped-lag"]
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

fn project(label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("xpx-workflow-{label}-{}", std::process::id()));
    if dir.exists() {
        fs::remove_dir_all(&dir).expect("pre-clean");
    }
    fs::create_dir(&dir).expect("project");
    dir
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
fn policy_and_workflow_selectors_share_one_configuration() {
    let dir = project("policy");
    let config = r#"
[per-file-ignores]
"features.py" = ["rolling-crosses-groups"]
[canonical-apis]
"math.erf" = {replacement = "billing.distributions.erf", files = ["features.py"]}
[[policy]]
id = "internal"
kind = "ban-imports"
imports = ["billing.private"]
message = "Use public entry points."
"#;
    let manifest = dir.join("feature-engineering.json");
    fs::write(&manifest, MANIFEST).expect("manifest");
    fs::write(dir.join("xpx.toml"), config).expect("config");
    fs::write(
        dir.join("features.py"),
        format!("import billing.private\nfrom math import erf\n{FEATURES}"),
    )
    .expect("source");
    let run = |extra: &[&str]| {
        let mut args = vec!["check", "features.py", "--exit-zero", "--format", "concise"];
        args.extend_from_slice(extra);
        cli(&dir, &args)
    };
    let all = run(&[]);
    for id in [
        "python/canonical-api",
        "policy/internal",
        "feature-engineering/rolling-includes-current",
    ] {
        assert!(all.contains(id), "{all}");
    }
    assert!(!all.contains("rolling-crosses-groups"), "{all}");
    let selected = run(&["--select", "policy/internal,feature-engineering"]);
    assert!(
        selected.contains("policy/internal")
            && selected.contains("rolling-includes-current")
            && !selected.contains("canonical-api"),
        "{selected}"
    );
    fs::write(&manifest, "{").expect("invalid manifest");
    assert!(Config::discover(std::slice::from_ref(&dir)).is_err());
    assert!(run(&["--select", "policy/internal"]).contains("policy/internal"));
    cli(
        &dir,
        &[
            "policy",
            "test",
            "--path",
            "features.py",
            "--snippet",
            "import billing.private",
            "--expect",
            "policy/internal",
        ],
    );
    fs::remove_dir_all(dir).expect("cleanup");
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
    let dir = project("selection");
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
    assert!(Config::discover(std::slice::from_ref(&dir)).is_ok());
    fs::write(&pyproject, "[tool.xpx]").expect("default");
    assert!(Config::discover(std::slice::from_ref(&dir)).is_err());
    for flags in [["--select", "pandas"], ["--ignore", "feature-engineering"]] {
        check_cli("features.py", &flags);
        check_cli(
            "features.py",
            &["--config", "pyproject.toml", flags[0], flags[1]],
        );
    }
    fs::write(&pyproject, "[tool.xpx]\nselect=['pandas']").expect("select pandas");
    check_cli("features.py", &[]);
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
        "{FRAME}from sklearn.model_selection import KFold, TimeSeriesSplit\nfolds=KFold(2,shuffle=True).split(df)"
    );
    let rules = RuleSet::from_selectors(&["time-series".to_owned()], &[]).expect("known");
    let result = xpx::check_source(&code, Path::new("split.py"), &rules);
    assert_eq!(apply_fixes(&code, &result.diagnostics, false).1, 0);
    let (fixed, count) = apply_fixes(&code, &result.diagnostics, true);
    assert_eq!(count, 1);
    assert!(
        fixed.contains("TimeSeriesSplit(n_splits=2).split(df)"),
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

fn diagnostic_without_fix(source: &str, rule: &str) {
    let rules = RuleSet::from_selectors(&[rule.to_string()], &[]).expect("known");
    let result = xpx::check_source(source, Path::new("source.py"), &rules);
    assert!(result.syntax_error.is_none(), "{source}");
    assert_eq!(result.diagnostics.len(), 1, "{source}");
    assert!(result.diagnostics[0].fix.is_none(), "{source}");
}

#[test]
fn pipeline_fix_preserves_parameter_routing_and_encoder_state() {
    for (consumer, params, after) in [
        (
            "validation_curve",
            ", param_name='depth', param_range=[2,3]",
            "",
        ),
        ("cross_validate", ", params=options", ""),
        ("cross_val_score", ", fit_params=options", ""),
        ("cross_val_score", "", "\n    enc.transform(test)"),
    ] {
        let source = format!(
            "from sklearn.preprocessing import TargetEncoder\nfrom sklearn.model_selection import {consumer} as score\ndef train(X,y,model,test):\n    enc=TargetEncoder()\n    results=score(model,enc.fit_transform(X,y),y{params}){after}"
        );
        diagnostic_without_fix(
            &source,
            "feature-engineering/target-encoder-before-outer-cv",
        );
    }
}

#[test]
fn forward_split_needs_a_row_for_the_initial_training_set() {
    for count in [3, 4] {
        let code = format!(
            "{FRAME}from sklearn.model_selection import KFold\nKFold(n_splits={count}).split(df)"
        );
        diagnostic_without_fix(&code, "time-series/random-time-split");
    }
}

#[test]
fn normalized_owners_and_toml_precedence() {
    let dir = project("owners");
    let file = dir.join("features.py");
    fs::write(&file, FEATURES).expect("features");
    let manifest = dir.join("feature-engineering.json");
    let toml = dir.join("pyproject.toml");
    let run = || {
        cli(
            &dir,
            &["check", "features.py", "--exit-zero", "--format", "concise"],
        )
    };
    for owner in ["./features.py", "sub/../features.py"] {
        fs::write(&manifest, MANIFEST.replace("features.py", owner)).expect("manifest");
        assert!(run().contains("rolling-crosses-groups"));
        let declaration = format!(
            "[[tool.xpx.workflow.features]]\nowner='{owner}'\nnode='historical_price'\nrolling={{source='price',prior_only=true}}"
        );
        fs::write(&toml, declaration).expect("owner");
        let text = run();
        assert!(
            text.contains("rolling-includes-current") && !text.contains("rolling-crosses-groups"),
            "{text}"
        );
        fs::remove_file(&toml).expect("clear");
    }
    for field in [
        "target='other'",
        "group_keys=['other']",
        "prior_only=true",
        "prior_only=false",
        "group_keys=[]",
    ] {
        fs::write(&toml, format!("[tool.xpx.workflow]\n{field}")).expect("metadata");
        assert!(!run().contains("feature-engineering/"), "{field}");
    }
    for text in [
        "[workflow]\nprior_onyl=true",
        "[[workflow.features]]\nowner='features.py'\nnode='f'\nrollling={source='price'}",
        "[[workflow.features]]\nowner='features.py'\nnode='f'\nrolling={source='price',prior_onyl=true}",
    ] {
        assert!(Config::parse_xpx_toml(text, &dir, None).is_err(), "{text}");
    }
    fs::remove_dir_all(dir).expect("cleanup");
}

#[cfg(unix)]
#[test]
fn symlinked_workflow_paths_match_their_real_owners() {
    use std::os::unix::fs::symlink;
    let dir = project("links");
    let root = dir.join("real");
    fs::create_dir(&root).expect("real root");
    let source = root.join("features.py");
    fs::write(&source, FEATURES).expect("source");
    let link = dir.join("linked");
    symlink(&root, &link).expect("link project");
    symlink(&source, dir.join("linked.py")).expect("link source");
    symlink(&source, root.join("alias.py")).expect("in-project alias");
    fs::write(root.join("feature-engineering.json"), MANIFEST).expect("manifest");
    let check_paths = || {
        let config = Config::discover(std::slice::from_ref(&link)).expect("linked project");
        for path in [
            &source,
            &dir.join("linked.py"),
            &link.join("features.py"),
            &root.join("alias.py"),
        ] {
            let result =
                xpx::check_source_with_config(FEATURES, path, &RuleSet::default(), &config);
            assert!(
                result
                    .diagnostics
                    .iter()
                    .any(|d| d.rule.name == "rolling-includes-current"),
                "{path:?}"
            );
        }
    };
    check_paths();
    fs::write(
        root.join("xpx.toml"),
        r"
        [[workflow.features]]
        owner='./features.py'
        node='historical_price'
        rolling={source='price',prior_only=true}
    ",
    )
    .expect("toml");
    check_paths();
    fs::remove_dir_all(dir).expect("cleanup");
}

#[test]
fn declared_keys_must_be_covered_in_direct_and_lambda_rolls() {
    let config = ROLL.replace("[\"zone\"]", "['zone','market']");
    for (keys, expected) in [
        ("['market','zone'] ", vec!["rolling-includes-current"]),
        (
            "'zone'",
            vec!["rolling-crosses-groups", "rolling-includes-current"],
        ),
        (
            "'other'",
            vec!["rolling-crosses-groups", "rolling-includes-current"],
        ),
        (
            "['zone','market','extra']",
            vec!["rolling-crosses-groups", "rolling-includes-current"],
        ),
        ("keys", vec![]),
    ] {
        for reduction in [
            "rolling(24).mean()",
            "transform(lambda v: v.rolling(24).mean())",
        ] {
            let src =
                format!("def f(frame):\n    return frame.groupby({keys})['price'].{reduction}");
            assert_eq!(
                check(&src, "feature-engineering", &config),
                expected,
                "{src}"
            );
        }
    }
}

#[test]
fn holdout_evidence_is_partition_specific() {
    let source = "import pandas as pd\nfrom sklearn.model_selection import train_test_split\nfrom utilsforecast.losses import mape\ndf=pd.DataFrame({'ds':[1,2,3,4],'y':[0,2,3,4]})\ntrain,test=train_test_split(df,shuffle=False,test_size=1)\nmape(test,models=['pred'])";
    let rule = "time-series/mape-on-intermittent";
    assert_eq!(check(source, rule, ""), [] as [&str; 0]);
    assert_eq!(
        check(&source.replace("[0,2,3,4]", "[3,2,1,0]"), rule, ""),
        ["mape-on-intermittent"]
    );
    assert_eq!(
        check(&source.replace("shuffle=False", "shuffle=True"), rule, ""),
        [] as [&str; 0]
    );
    assert_eq!(
        check(
            &format!(
                "{FRAME}from utilsforecast.losses import mape\nmape(df,['pred'],'unique_id','other')"
            ),
            rule,
            ""
        ),
        [] as [&str; 0]
    );
    assert_eq!(
        check(FAULTS, rule, "[workflow]\nintermittent=true"),
        ["mape-on-intermittent"]
    );
}

#[test]
fn time_order_and_column_guards() {
    let gap = format!("{FRAME}df.sort_values('ds')['y'].shift(1)").replace("1,3,1", "3,1,1");
    assert_eq!(
        check(&gap, "time-series/gap-unsafe-lag", ""),
        ["gap-unsafe-lag"]
    );
    let sorted = FRAME.replace("})", "}).sort_values(['unique_id','ds'])");
    let fit = format!(
        "{sorted}from mlforecast import MLForecast\nm=MLForecast(models=[],freq=1,lags=[1])\nm.fit(df.sort_values('ds'))"
    );
    assert_eq!(
        check(&fit, "time-series/ungrouped-lag", ""),
        ["ungrouped-lag"]
    );
    for src in [
        fit.replace("m.fit(df.sort_values('ds'))","m.fit(df.sort_values('ds'),sort_df=True)"),
        format!("{FRAME}df['unique_id'].shift(1)"),
        format!("{FRAME}df.sample(n=1,axis=1)"),
        format!("{FRAME}df.sample(frac=0.5,axis='columns')"),
        "import pandas as pd\nimport sklearn.model_selection as ms\ndef f():\n    df=pd.DataFrame({'ds':[1,2]})\n    return ms.train_test_split(df)\nms.train_test_split=custom\nf()".to_owned()
    ]{
        assert!(check(&src,"time-series","").is_empty(),"{src}");
    }
    let text = cli(Path::new("."), &["rule", "time-series/random-time-split"]);
    assert!(
        text.lines()
            .any(|line| line.starts_with("opt-in:") && line.ends_with("true"))
    );
}

#[test]
fn pipeline_fix_does_not_reorder_side_effects() {
    for (model, encoder) in [
        ("make_model(seed := 7)", "TargetEncoder(random_state=seed)"),
        ("model", "TargetEncoder(random_state=(seed := 7))"),
        (
            "make_model(options.pop('key'))",
            "TargetEncoder(random_state=options['key'])",
        ),
        ("model", "TargetEncoder(random_state=next_seed())"),
        ("factory.model", "TargetEncoder()"),
    ] {
        let source = TRAIN.replace(
            "model, TargetEncoder().fit_transform",
            &format!("{model}, {encoder}.fit_transform"),
        );
        diagnostic_without_fix(
            &source,
            "feature-engineering/target-encoder-before-outer-cv",
        );
    }
}

#[test]
fn grouped_shift_returns_an_ungrouped_series() {
    let source =
        "def f(frame):\n    return frame.groupby('zone')['price'].shift(1).rolling(3).mean()";
    for code in [
        source.to_owned(),
        source.replace("(3)", "(3,min_periods=1)"),
    ] {
        assert_eq!(
            check(&code, "feature-engineering", ROLL),
            ["rolling-crosses-groups"]
        );
    }
    let body = "frame.groupby('zone')['price'].transform(lambda x: x.rolling(3).mean())";
    for code in [
        format!("def outer(frame):\n    def f():\n        return {body}"),
        format!("def f(frame):\n    result = {body}\n    frame=other\n    return result"),
        format!(
            "def f(frame):\n    def replace():\n        nonlocal frame\n        frame=other\n    replace()\n    return {body}"
        ),
    ] {
        assert!(
            check(&code, "feature-engineering", ROLL).is_empty(),
            "{code}"
        );
    }
}

#[test]
fn metrics_respect_positional_target_and_repeated_loads() {
    let imports =
        "from utilsforecast.losses import mape\nfrom utilsforecast.evaluation import evaluate\n";
    let rule = "time-series/mape-on-intermittent";
    for call in [
        "mape(df,['pred'],'unique_id')",
        "evaluate(df,[mape],['pred'],None,None,'unique_id','ds')",
    ] {
        let code = format!("{FRAME}{imports}{call}");
        assert_eq!(check(&code, rule, ""), ["mape-on-intermittent"]);
        for suffix in [",'other')", ",target_col='other')"] {
            let code = format!("{FRAME}{imports}{}{suffix}", call.trim_end_matches(')'));
            assert!(check(&code, rule, "").is_empty(), "{code}");
        }
    }
    let body = format!("{FRAME}return evaluate(df,metrics=[mape])").replace('\n', "\n    ");
    for metrics in ["[mape]", "(mape,)"] {
        let other = body.replace("[mape]", metrics);
        let code = format!("{imports}def first():\n    {body}\ndef second():\n    {other}");
        assert_eq!(
            check(&code, rule, ""),
            ["mape-on-intermittent"; 2],
            "{code}"
        );
    }
    let unknown = format!("{imports}def first():\n    {body}\npatch(mape)");
    assert_eq!(check(&unknown, rule, ""), [] as [&str; 0]);
}

#[test]
fn sample_axis_and_shuffle_split_defaults() {
    let rule = "time-series/random-time-split";
    for call in [
        "sample(1,None,False,None,None,1)",
        "sample(1,None,False,None,None,axis)",
        "sample(n=1,axis=which)",
    ] {
        assert!(
            check(&format!("{FRAME}df.{call}"), rule, "").is_empty(),
            "{call}"
        );
    }
    for call in [
        "sample(n=1,axis=0)",
        "sample(n=1,axis='index')",
        "sample(None,0.5,False,None,None,0)",
    ] {
        assert_eq!(
            check(&format!("{FRAME}df.{call}"), rule, ""),
            ["random-time-split"]
        );
    }
    let split = |ds: &str| {
        format!(
            "import pandas as pd\nfrom sklearn.model_selection import ShuffleSplit as S\ndf=pd.DataFrame({{'ds':[{ds}]}})\nS().split(df)"
        )
    };
    diagnostic_without_fix(&split("1,2,3,4,5,6,7,8,9,10"), rule);
    let code = split("1,2,3,4,5,6,7,8,9,10,11");
    let rules = RuleSet::from_selectors(&[rule.to_string()], &[]).expect("known");
    let result = xpx::check_source(&code, Path::new("source.py"), &rules);
    let (fixed, count) = apply_fixes(&code, &result.diagnostics, true);
    assert_eq!(count, 1);
    assert!(
        fixed.contains("TimeSeriesSplit(n_splits=10).split(df)"),
        "{fixed}"
    );
}

#[test]
fn training_panel_evidence_is_partition_specific() {
    let code = format!(
        "{FRAME}from sklearn.model_selection import train_test_split\nfrom mlforecast import MLForecast\ntrain,test=train_test_split(df,shuffle=False,test_size=1)\nm=MLForecast(models=[],freq=1,lags=[1])\nm.fit(train)"
    );
    let rule = "time-series/ungrouped-lag";
    assert_eq!(check(&code, rule, ""), [] as [&str; 0]);
    assert_eq!(
        check(&code.replace("shuffle=False", "shuffle=True"), rule, ""),
        [] as [&str; 0]
    );
    assert_eq!(
        check(&code.replace(",test_size=1", ""), rule, ""),
        [] as [&str; 0]
    );
    assert_eq!(
        check(&code.replace("'a','a','b'", "'a','b','b'"), rule, ""),
        ["ungrouped-lag"]
    );
}

#[test]
fn rolling_consumers_do_not_establish_grouping() {
    let rule = "feature-engineering/rolling-crosses-groups";
    for expr in [
        "frame.groupby('zone')['price'].shift(1).rolling(3).apply(np.mean)",
        "frame['price'].rolling(24).apply(fn)",
        "frame['price'].rolling(24).mean().transform(fn)",
        "frame['price'].rolling(24).mean().apply(fn)",
    ] {
        let code = format!("def f(frame):\n    return {expr}");
        assert_eq!(
            check(&code, rule, ROLL),
            ["rolling-crosses-groups"],
            "{code}"
        );
    }
    for expr in [
        "frame.groupby('zone')['price'].rolling(3).apply(np.mean)",
        "frame.groupby('zone')['price'].apply(lambda s: s.rolling(3).apply(np.mean))",
        "frame.groupby('zone')['price'].transform(lambda s: s.shift(1).rolling(3).mean())",
    ] {
        let code = format!("def f(frame):\n    return {expr}");
        assert_eq!(check(&code, rule, ROLL), [] as [&str; 0], "{code}");
    }
}

#[test]
fn shifted_group_accepts_literal_fill() {
    for shift in ["shift(1,fill_value=0)", "shift(periods=1,fill_value=0)"] {
        let code = format!(
            "def f(frame):\n    return frame.groupby('zone')['price'].{shift}.rolling(3).mean()"
        );
        assert_eq!(
            check(&code, "feature-engineering", ROLL),
            ["rolling-crosses-groups"],
            "{code}"
        );
    }
}

#[test]
fn rebound_lambda_parameter_is_not_a_group() {
    for expr in [
        "((s := other), s.rolling(3).mean())[1]",
        "((s := other), s.shift(1).rolling(3).mean())[1]",
    ] {
        let code = format!(
            "def f(frame):\n    return frame.groupby('other')['price'].transform(lambda s: {expr})"
        );
        assert_eq!(
            check(&code, "feature-engineering", ROLL),
            [] as [&str; 0],
            "{code}"
        );
    }
}

#[test]
fn trailing_shift_is_never_fixed_twice() {
    let config = Config::parse_xpx_toml(ROLL, Path::new(""), None).expect("workflow");
    let rules = RuleSet::from_selectors(
        &["feature-engineering/rolling-includes-current".to_owned()],
        &[],
    )
    .expect("known");
    for expr in [
        "frame['price'].rolling(3).mean().shift(1)",
        "frame.groupby('zone')['price'].transform(lambda s: s.rolling(3).sum().shift(periods=1))",
    ] {
        let code = format!("def f(frame):\n    return {expr}");
        let result =
            xpx::check_source_with_config(&code, Path::new("features.py"), &rules, &config);
        assert!(result.syntax_error.is_none());
        assert_eq!(result.diagnostics.len(), 1, "{code}");
        assert!(result.diagnostics[0].fix.is_none(), "{code}");
    }
}

#[test]
fn direct_lags_use_only_the_selected_partition() {
    let source = format!(
        "{FRAME}from sklearn.model_selection import train_test_split\ntrain,test=train_test_split(df,shuffle=False,test_size=1)\ntrain['y'].shift(1)"
    );
    assert_eq!(check(&source, "time-series", ""), ["gap-unsafe-lag"]);
    let panel = source.replace("'a','a','b'", "'a','b','b'");
    assert_eq!(check(&panel, "time-series", ""), ["ungrouped-lag"]);
    assert_eq!(
        check(
            &source.replace("shuffle=False", "shuffle=True"),
            "time-series",
            ""
        ),
        ["random-time-split"]
    );
    let holdout = source
        .replace("test_size=1", "test_size=2")
        .replace("train['y']", "test['y']");
    assert_eq!(check(&holdout, "time-series", ""), ["ungrouped-lag"]);
}

#[test]
fn transform_axis_must_be_unambiguous() {
    for axis in ["1", "axis=1", "axis_name"] {
        let code = format!("{FRAME}df.transform('shift',{axis})");
        assert_eq!(check(&code, "time-series", ""), [] as [&str; 0], "{code}");
    }
    assert_eq!(
        check(&format!("{FRAME}df.transform('shift')"), "time-series", ""),
        ["ungrouped-lag"]
    );
}

#[test]
fn rolling_assignment_reads_the_frame_before_writing_the_target() {
    let code = "def f(frame):\n    frame['history'] = frame['price'].rolling(3).mean()";
    assert_eq!(
        check(code, "feature-engineering", ROLL),
        ["rolling-crosses-groups", "rolling-includes-current"]
    );
    for earlier in ["alias = frame", "frame['price'] = other", "mutate(frame)"] {
        let changed = code.replace(
            "frame['history']",
            &format!("{earlier}\n    frame['history']"),
        );
        assert_eq!(
            check(&changed, "feature-engineering", ROLL),
            [] as [&str; 0],
            "{changed}"
        );
    }
    let augmented = code.replace(" = ", " += ");
    assert_eq!(
        check(&augmented, "feature-engineering", ROLL),
        [] as [&str; 0]
    );
}

#[test]
fn lag_assignment_reads_the_partition_before_writing_the_target() {
    let code = format!(
        "{FRAME}from sklearn.model_selection import train_test_split\ntrain,test=train_test_split(df, shuffle=False, test_size=1)\ntrain['lag'] = train['y'].shift(1)"
    );
    assert_eq!(check(&code, "time-series", ""), ["gap-unsafe-lag"]);
    let panel = code.replace("'a','a','b'", "'a','b','b'");
    assert_eq!(check(&panel, "time-series", ""), ["ungrouped-lag"]);
    for earlier in ["alias = train", "train['y'] = other", "mutate(train)"] {
        let changed = code.replace("train['lag']", &format!("{earlier}\ntrain['lag']"));
        assert_eq!(
            check(&changed, "time-series", ""),
            [] as [&str; 0],
            "{changed}"
        );
    }
}

#[test]
fn transform_requires_a_known_nonzero_lag() {
    for call in [
        "transform('shift', periods=0)",
        "transform('shift', periods=n)",
        "shift(periods=0)",
    ] {
        let code = format!("{FRAME}df.{call}");
        assert_eq!(check(&code, "time-series", ""), [] as [&str; 0], "{code}");
    }
    let code = format!("{FRAME}df.transform('shift', periods=1)");
    assert_eq!(check(&code, "time-series", ""), ["ungrouped-lag"]);
}
