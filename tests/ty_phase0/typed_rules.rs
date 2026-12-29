use std::path::Path;
use xpx::config::Config;
use xpx::diagnostic::{Diagnostic, Fact, apply_fixes};
use xpx::registry::RuleSet;
use xpx::types::{TypeUncertainty, check_source_hermetic};

const COLLECT: &str = "polars/polars-collect-in-loop";

fn findings(rule: &str, source: &str) -> Vec<Diagnostic> {
    let rules = RuleSet::from_selectors(&[rule.into()], &[]).expect("typed selector");
    let result = check_source_hermetic(source, Path::new("example.py"), &rules, &Config::default());
    assert!(
        result.io_error.is_none() && result.syntax_error.is_none(),
        "{result:?}"
    );
    for diagnostic in &result.diagnostics {
        assert_eq!(diagnostic.rule.id, rule);
        assert!(!diagnostic.evidence.is_empty());
        for evidence in &diagnostic.evidence {
            assert_ne!(&source[evidence.range], "");
            let Fact::Type(fact) = &evidence.fact;
            assert!(
                fact.matched && fact.uncertainty == TypeUncertainty::None,
                "{fact:?}"
            );
        }
    }
    result.diagnostics
}

#[test]
fn collect_requires_a_lazy_receiver_and_repeated_execution() {
    let source = r"
import polars as pl
lf = pl.LazyFrame()
lf.collect()
for i in range(3):
    lf.collect()
xs = [lf.collect() for i in range(3)]
ys = [v for v in lf.collect()]
zs = (lf.collect() for i in range(3))
while lf.collect():
    break
def f(unknown, mixed: pl.LazyFrame | pl.DataFrame):
    for i in range(3):
        unknown.collect()
        mixed.collect()
        pl.DataFrame().collect()
        def inner():
            lf.collect()
";
    let diagnostics = findings(COLLECT, source);
    assert_eq!(
        diagnostics
            .iter()
            .map(|d| d.location.line.get())
            .collect::<Vec<_>>(),
        [6, 7, 10]
    );
    assert_eq!(apply_fixes(source, &diagnostics, false).1, 0);
    let (fixed, count) = apply_fixes(source, &diagnostics, true);
    assert_eq!(count, 2, "{fixed}");
    assert_eq!(fixed.matches("pl.collect_all(").count(), 2);
    assert_eq!(findings(COLLECT, &fixed).len(), 1);
}

#[test]
fn disk_and_unsaved_stdin_use_the_same_imported_type() {
    use std::process::Command;
    let project = super::TempWorkspace::new("collect");
    project.write(
        "helper.py",
        "import polars as pl\ndef frame(): return pl.LazyFrame()\n",
    );
    let source = "import polars\nfrom helper import frame\nfor _ in range(2): frame().collect()\n";
    let file = project.write("consumer.py", source);
    let run = |args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_xpx"));
        cmd.current_dir(project.path())
            .args(["check", "--format", "json", "--select", COLLECT])
            .args(args);
        if args.contains(&"-") {
            cmd.stdin(std::fs::File::open(&file).expect("stdin"));
        }
        let output = cmd.output().expect("check");
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let report: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).expect("JSON");
        assert_eq!(report[0]["rule"], COLLECT);
        output.stdout
    };
    run(&["-", "--stdin-filename", "virtual.py"]);
    for name in ["a.py", "b.py", "c.py"] {
        project.write(name, source);
    }
    assert_eq!(run(&["--jobs", "1", "."]), run(&["--jobs", "4", "."]));
}
