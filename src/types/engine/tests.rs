use std::path::Path;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::{Evidence, Fact};
use crate::registry::{FixSafety, Pack, RuleMeta, RuleSet, Severity};
use crate::types::{ProbeId, TypeProvider};
use crate::{CheckOptions, FixOutput, check_source_with_options};

thread_local! {
    static QUERIES: std::cell::RefCell<Vec<salsa::DatabaseKeyIndex>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub(crate) fn storage() -> salsa::Storage<crate::types::XpxDb> {
    QUERIES.with_borrow_mut(Vec::clear);
    salsa::Storage::new(Some(Box::new(|event| {
        if let salsa::EventKind::WillExecute { database_key } = event.kind {
            QUERIES.with_borrow_mut(|queries| queries.push(database_key));
        }
    })))
}

pub(crate) static RULE: RuleMeta = RuleMeta {
    id: "polars/test-probe",
    name: "test-probe",
    pack: Pack::Polars,
    severity: Severity::Warning,
    fix_safety: FixSafety::Safe,
    summary: "Test-only receiver probe",
};

pub(crate) fn check_probe(checker: &mut Checker<'_>, call: &ExprCall) {
    if !checker.is_rule_enabled(&RULE) || call.func.as_name_expr().is_none_or(|n| n.id != "observe")
    {
        return;
    }
    let Some(arg) = call.arguments.args.first() else {
        return;
    };
    let facts = checker.facts().expect("typed handler requires facts");
    assert!(std::ptr::eq(
        facts.parsed().syntax().body.as_ptr(),
        checker.module_body().as_ptr()
    ));
    let evidence = facts
        .provider()
        .matches_probe(arg, ProbeId::PolarsLazyFrame);
    if !evidence.matched {
        return;
    }
    let mut diagnostic = checker.diagnostic(&RULE, call.range(), "LazyFrame");
    diagnostic.evidence.push(Evidence {
        range: arg.range(),
        fact: Fact::Type(evidence),
    });
    let rename = Edit::range_replacement("observed".into(), call.func.range());
    diagnostic.fix = Some(if call.arguments.args.len() == 1 {
        Fix::safe_edit(rename)
    } else {
        // Deliberately request an edit in another cell to exercise the rejection path.
        Fix::safe_edits(rename, [Edit::insertion("# note\n".into(), 0.into())])
    });
    checker.emit(diagnostic);
}

pub(crate) fn options() -> CheckOptions {
    CheckOptions {
        rule_set: RuleSet::with_test_probe(),
        jobs: 1,
        ..CheckOptions::default()
    }
}

#[test]
fn stdin_and_cell_safe_fix() {
    let source = "import polars as pl\nx = pl.LazyFrame()\nobserve(x)\n";
    let mut options = options();
    let result = check_source_with_options(source, Path::new("-"), &options);
    assert!(result.io_error.is_none(), "{:?}", result.io_error);
    assert_eq!(result.diagnostics.len(), 1);
    assert!(matches!(result.diagnostics[0].evidence[0].fact, Fact::Type(ref fact) if fact.matched));
    options.fix_output = FixOutput::Diff;
    let result = check_source_with_options(source, Path::new("virtual.py"), &options);
    assert_eq!(
        result.diff.expect("stdin diff").fixed,
        source.replace("observe", "observed")
    );
    let nb = serde_json::json!({
        "nbformat": 4, "nbformat_minor": 5, "metadata": {},
        "cells": [
            {"id":"a", "cell_type":"code","execution_count":1,"metadata":{},"outputs":[],"source":"import polars as pl\nx = pl.LazyFrame()"},
            {"id":"b", "cell_type":"code","execution_count":2,"metadata":{},"outputs":[],"source":"observe(x)"}
        ]
    });
    let result = check_source_with_options(&nb.to_string(), Path::new("virtual.ipynb"), &options);
    assert_eq!(result.fixes_applied, 1, "{result:?}");
    let preview = result.diff.expect("notebook diff").fixed;
    let cross_cell = nb.to_string().replace("observe(x)", "observe(x, 1)");
    let refused = check_source_with_options(&cross_cell, Path::new("virtual.ipynb"), &options);
    assert_eq!(refused.fixes_applied, 0);
    assert_eq!(refused.fix_warnings.len(), 1);
    assert!(refused.diff.is_none());
    assert!(refused.diagnostics[0].fix.is_none());
    let path = std::env::temp_dir().join(format!("xpx-typed-{}.IPYNB", std::process::id()));
    std::fs::write(&path, nb.to_string()).expect("write notebook");
    let paths = std::slice::from_ref(&path);
    let disk = crate::check_paths(paths, &options).expect("disk preview");
    assert_eq!(disk.diffs.len(), 1, "{disk:?}");
    assert_eq!(disk.diffs[0].fixed, preview);
    assert_eq!(
        std::fs::read_to_string(&path).expect("original"),
        nb.to_string()
    );
    options.fix_output = FixOutput::InPlace;
    options.fix = true;
    let disk = crate::check_paths(paths, &options).expect("disk fix");
    assert_eq!(disk.fixes_applied, 1, "{disk:?}");
    assert_eq!(
        std::fs::read_to_string(&path).expect("fixed notebook"),
        preview
    );
    std::fs::remove_file(path).expect("clean up");
    let fixed: serde_json::Value = serde_json::from_str(&preview).expect("JSON");
    assert_eq!(fixed["cells"][1]["id"], "b");
    assert!(
        fixed["cells"][1]["source"]
            .to_string()
            .contains("observed(x)")
    );
}

#[test]
fn gate_selects_one_parser_per_source() {
    let source = "import polars as pl\nobserve(pl.LazyFrame())\n";
    let mut options = options();
    let path = Path::new("gated.py");
    let run = |source, options: &CheckOptions, expected| {
        let before = (crate::PARSES.get(), super::DBS.get());
        let session = crate::Session::new(options, &[]);
        let result = crate::check_cached_source(
            path,
            std::borrow::Cow::Borrowed(source),
            options,
            crate::FixExecution::InMemory,
            &session,
        );
        assert!(result.io_error.is_none(), "{result:?}");
        let typed_parses = session.engine.shared.get().map_or(0, |db| {
            use salsa::{Database, plumbing::AsId};
            use ty_python_semantic::Db;
            let db = db.as_ref().expect("db").lock().expect("db handle");
            let file = db.open_target_file(path).expect("input");
            let id = db.program_file(file).python_file(&*db).as_id();
            QUERIES.with_borrow(|queries| {
                queries
                    .iter()
                    .filter(|key| {
                        key.key_index() == id
                            && db.ingredient_debug_name(key.ingredient_index()) == "parsed_module"
                    })
                    .count()
            })
        });
        assert_eq!(typed_parses, expected);
        assert_eq!(crate::PARSES.get() - before.0 + typed_parses, 1);
        assert_eq!(super::DBS.get() - before.1, expected, "{source}");
        assert_eq!(result.diagnostics.len(), expected, "{source}");
    };
    super::install(1, || {
        run(source, &options, 1);
        run("import os, polars as pl\nobserve(pl.LazyFrame())\n", &options, 1);
        run("from polars import LazyFrame\nobserve(LazyFrame())\n", &options, 1);
        run("from .polars import polars\nfrom unrelated import polars\nimport other as polars\n# import polars\ns = 'import polars'\n", &options, 0);
        run("def f():\n    yield from polars\nraise ValueError from polars\n", &options, 0);
        options.type_check = crate::config::TypeCheckMode::Off;
        run(source, &options, 0);
        options.type_check = crate::config::TypeCheckMode::Auto;
        options.rule_set = RuleSet::from_selectors(&["polars/polars-dataframe-orient".into()], &[]).expect("pure rule");
        run(source, &options, 0);
    }).expect("typed pool");
}

#[test]
fn deep_disk_stdin_and_hermetic_checks_use_typed_pool() {
    let source = format!(
        "import polars as pl\nobserve(pl.LazyFrame())\nx = 0{}\n",
        " + 1".repeat(2000)
    );
    let path = std::env::temp_dir().join(format!("xpx-deep-{}.py", std::process::id()));
    let paths = [path.with_extension("other.py"), path];
    for path in &paths {
        std::fs::write(path, &source).expect("deep target");
    }
    let mut options = options();
    for jobs in [1, 3] {
        options.jobs = jobs;
        assert_eq!(
            crate::in_pool(&options, || Ok(rayon::current_num_threads())).expect("pool"),
            jobs
        );
        let result = crate::check_paths(&paths, &options).expect("disk");
        assert_eq!(result.diagnostics.len(), 2, "{result:?}");
        let result = check_source_with_options(&source, Path::new("-"), &options);
        assert_eq!(result.diagnostics.len(), 1, "{result:?}");
    }
    if let Some(threads) = std::env::var("RAYON_NUM_THREADS")
        .ok()
        .and_then(|v| v.parse::<std::num::NonZeroUsize>().ok())
    {
        assert_eq!(
            super::install(0, rayon::current_num_threads).expect("default pool"),
            threads.get()
        );
    }
    let result = super::check_source_hermetic(
        &source,
        Path::new("samples/polars/deep.py"),
        &options.rule_set,
        &options.config,
    );
    assert_eq!(result.diagnostics.len(), 1, "{result:?}");
    for path in paths {
        std::fs::remove_file(path).expect("clean up");
    }
}
