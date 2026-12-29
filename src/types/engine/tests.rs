use std::fs;
use std::path::{Path, PathBuf};

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::{Evidence, Fact};
use crate::registry::{FixSafety, Pack, RuleMeta, RuleSet, Severity};
use crate::types::{ProbeId, TypeProvider};
use crate::{CheckOptions, FixOutput, check_source_with_options};

pub(crate) struct Project(pub PathBuf);

impl Project {
    pub fn new() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("xpx-typed-{}-{id}", std::process::id()));
        fs::create_dir(&root).expect("create project");
        Self(root)
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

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
    if !checker.is_rule_enabled(&RULE) {
        return;
    }
    let replacement = match call.func.as_name_expr().map(|name| name.id.as_str()) {
        Some("observe") => "observed",
        Some("observe_twice") => "observe",
        _ => return,
    };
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
    diagnostic
        .evidence
        .push(Evidence::new(arg.range(), Fact::Type(evidence)));
    let rename = Edit::range_replacement(replacement.into(), call.func.range());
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
    let two_pass = nb.to_string().replace("observe(x)", "observe_twice(x)");
    let result = check_source_with_options(&two_pass, Path::new("virtual.ipynb"), &options);
    assert_eq!(result.fixes_applied, 2, "{result:?}");
    assert_eq!(result.diff.expect("two passes").fixed, preview);
    let cross_cell = nb.to_string().replace("observe(x)", "observe(x, 1)");
    let refused = check_source_with_options(&cross_cell, Path::new("virtual.ipynb"), &options);
    assert_eq!(refused.fixes_applied, 0);
    assert_eq!(refused.fix_warnings.len(), 1);
    assert!(refused.diff.is_none());
    assert!(refused.diagnostics[0].fix.is_none());
    let project = Project::new();
    let path = project.0.join("typed.IPYNB");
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
    let project = Project::new();
    let path = project.0.join("deep.py");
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
}

#[test]
fn same_named_siblings_resolve_locally_across_selections_and_edits() {
    let project = Project::new();
    let root = &project.0;
    let source = "import polars\nfrom utils import frame\nobserve_twice(frame)\n";
    for (name, implementation) in [
        ("a", "frame = 42\n"),
        ("b", "import polars as pl\nframe = pl.LazyFrame()\n"),
    ] {
        let dir = root.join(name);
        fs::create_dir(&dir).expect("directory");
        fs::write(dir.join("run.py"), source).expect("script");
        fs::write(dir.join("utils.py"), implementation).expect("sibling module");
    }
    let a = root.join("a/run.py");
    let b = root.join("b/run.py");
    let mut opts = options();
    for config in [
        crate::Config::default(),
        crate::Config::default_with_root(root),
    ] {
        opts.config = config;
        for paths in [
            vec![root.clone()],
            vec![b.clone(), a.clone()],
            vec![b.clone()],
        ] {
            let result = crate::check_paths(&paths, &opts).expect("check");
            assert!(result.io_errors.is_empty(), "{:?}", result.io_errors);
            assert_eq!(result.diagnostics.len(), 1, "{result:?}");
            assert_eq!(result.diagnostics[0].path, b);
        }
    }
    opts.fix = true;
    let result = crate::check_paths(std::slice::from_ref(root), &opts).expect("fix");
    assert_eq!(result.fixes_applied, 2, "{result:?}");
    assert_eq!(fs::read_to_string(a).expect("a"), source);
    assert_eq!(
        fs::read_to_string(b).expect("b"),
        source.replace("observe_twice", "observed")
    );
    opts.fix = false;
    let result = crate::check_paths(std::slice::from_ref(root), &opts).expect("recheck");
    assert!(
        result.diagnostics.is_empty() && result.io_errors.is_empty(),
        "{result:?}"
    );
}

#[test]
fn stdin_uses_the_canonical_buffer_key() {
    let opts = options();
    let source = "import polars as pl\nobserve(pl.LazyFrame())\n";
    for path in ["../pkg/new.py", "missing/../foo.py"] {
        let result = check_source_with_options(source, Path::new(path), &opts);
        assert_eq!(result.diagnostics.len(), 1, "{result:?}");
    }
    #[cfg(unix)]
    {
        let project = Project::new();
        let root = &project.0;
        fs::create_dir_all(root.join("a/sub")).expect("sub");
        std::os::unix::fs::symlink("a/sub", root.join("link")).expect("symlink");
        fs::write(
            root.join("a/factory.py"),
            "import polars as pl\nframe = pl.LazyFrame()\n",
        )
        .expect("module");
        let source = "import polars\nfrom factory import frame\nobserve(frame)\n";
        let result = check_source_with_options(source, &root.join("link/../new.py"), &opts);
        assert_eq!(result.diagnostics.len(), 1, "{result:?}");
    }
}

#[test]
fn staged_edits_refuse_concurrent_changes() {
    let project = Project::new();
    let path = project.0.join("file.py");
    fs::write(&path, "user edits").expect("concurrent edit");
    let target = fs::canonicalize(&path).expect("physical path");
    let error = crate::write_file_if_unchanged(&path, "fixed", Some("original"), Some(&target))
        .expect_err("stale");
    assert!(error.to_string().contains("file changed"));
    assert_eq!(fs::read_to_string(&path).expect("file"), "user edits");
    assert_eq!(fs::read_dir(&project.0).expect("listing").count(), 1);
}

#[cfg(unix)]
#[test]
fn staged_edits_refuse_retargeted_links_with_identical_bytes() {
    use std::os::unix::fs::symlink;
    let project = Project::new();
    let first = project.0.join("first.py");
    let second = project.0.join("second.py");
    let path = project.0.join("alias.py");
    let source = "import polars as pl\nobserve(pl.LazyFrame())\n";
    for file in [&first, &second] {
        fs::write(file, source).expect("identical file");
    }
    symlink(&first, &path).expect("initial link");
    let mut opts = options();
    opts.config = crate::Config::default_with_root(&project.0);
    opts.fix = true;
    opts.fix_output = FixOutput::Diff;
    let diff = super::install(1, || {
        let session = crate::Session::new(&opts, std::slice::from_ref(&path));
        crate::stage_file(&path, &opts, &rustc_hash::FxHashMap::default(), &session)
            .diff
            .expect("staged fix")
    })
    .expect("typed pool");
    assert_eq!(
        diff.path,
        fs::canonicalize(&first).expect("original target")
    );
    fs::remove_file(&path).expect("remove link");
    symlink(&second, &path).expect("retarget");
    let error =
        crate::write_file_if_unchanged(&path, &diff.fixed, Some(&diff.original), Some(&diff.path))
            .expect_err("different target");
    assert!(error.to_string().contains("file changed"));
    for file in [&first, &second] {
        assert_eq!(fs::read_to_string(file).expect("unchanged"), source);
    }
    assert_eq!(fs::read_dir(&project.0).expect("listing").count(), 3);
}

#[test]
fn probe_respects_pack_and_rule_ignores() {
    for selector in ["polars", RULE.name, RULE.id] {
        let selected = RuleSet::with_test_probe().without_selectors(&[selector]);
        assert!(!selected.is_enabled(&RULE));
        assert!(selected.type_packs().is_empty());
    }
}

#[cfg(unix)]
#[test]
fn symlinked_project_shares_database_and_cross_directory_imports() {
    let project = Project::new();
    let real = project.0.join("real");
    let alias = project.0.join("alias");
    fs::create_dir_all(real.join("src")).expect("src directory");
    std::os::unix::fs::symlink(&real, &alias).expect("project alias");
    fs::write(
        real.join("src/factory.py"),
        "import polars as pl\nframe = pl.LazyFrame()\n",
    )
    .expect("factory");
    let files = [alias.join("one/run.py"), real.join("two/run.py")];
    for path in &files {
        fs::create_dir_all(path.parent().expect("directory")).expect("scripts");
        fs::write(
            path,
            "import polars\nfrom factory import frame\nobserve(frame)\n",
        )
        .expect("consumer");
    }
    let mut opts = options();
    opts.config = crate::Config::default_with_root(&alias);
    super::install(1, || {
        let session = crate::Session::new(&opts, &files);
        let before = super::DBS.get();
        for path in &files {
            let result = crate::check_file_once(path, &opts, &session);
            assert_eq!(result.diagnostics.len(), 1, "{result:?}");
        }
        assert_eq!(super::DBS.get() - before, 1);
    })
    .expect("typed pool");
}

#[test]
fn unsaved_library_in_a_missing_directory_is_still_checked() {
    let project = Project::new();
    let mut opts = options();
    opts.config = crate::Config::default_with_root(&project.0);
    let path = project.0.join("new_dir/polars.py");
    let result = check_source_with_options("import polars\n", &path, &opts);
    assert!(result.used_types && result.io_error.is_none(), "{result:?}");
    assert!(!project.0.join("new_dir").exists());
}

#[test]
fn unsaved_local_library_shadows_the_same_stub_as_a_saved_file() {
    let project = Project::new();
    let scripts = project.0.join("scripts");
    fs::create_dir(&scripts).expect("scripts");
    let path = scripts.join("polars.py");
    let source = "class LazyFrame: pass\nimport polars as pl\nobserve(pl.LazyFrame())\n";
    let mut opts = options();
    opts.config = crate::Config::default_with_root(&project.0);
    for saved in [false, true] {
        if saved {
            fs::write(&path, source).expect("save local library");
        }
        let result = check_source_with_options(source, &path, &opts);
        assert!(
            result.used_types && result.io_error.is_none() && result.diagnostics.is_empty(),
            "{result:?}"
        );
    }
}

#[test]
fn sibling_library_shadows_stubs_only_for_its_own_script() {
    let project = Project::new();
    let root = &project.0;
    let script = root.join("scripts/run.py");
    let other = root.join("other/run.py");
    let source = "import polars as pl\nobserve(pl.LazyFrame())\n";
    for path in [&script, &other] {
        fs::create_dir_all(path.parent().expect("directory")).expect("scripts");
        fs::write(path, source).expect("consumer");
    }
    let module = root.join("scripts/polars.py");
    fs::write(&module, "class LazyFrame: pass\n").expect("shadow");
    let mut opts = options();
    opts.config = crate::Config::default_with_root(root);
    for package in [false, true] {
        if package {
            fs::create_dir(root.join("scripts/polars")).expect("package");
            fs::rename(&module, root.join("scripts/polars/__init__.py")).expect("package init");
        }
        let result = crate::check_paths(std::slice::from_ref(root), &opts).expect("check");
        assert!(result.io_errors.is_empty(), "{:?}", result.io_errors);
        assert_eq!(result.diagnostics.len(), 1, "{result:?}");
        assert_eq!(result.diagnostics[0].path, other);
        if package {
            let nested = root.join("scripts/polars/sub.py");
            fs::write(&nested, source).expect("package submodule");
            let result = crate::check_file(&nested, &opts);
            assert!(
                result.io_error.is_none() && result.diagnostics.is_empty(),
                "{result:?}"
            );
        }
        let result = check_source_with_options(source, &script, &opts);
        assert!(
            result.io_error.is_none() && result.diagnostics.is_empty(),
            "{result:?}"
        );
    }
}

#[test]
fn stale_virtual_environment_preserves_pure_checks_but_explicit_python_is_strict() {
    // Set VIRTUAL_ENV only in a child test process, never in the concurrent test runner.
    const CHILD: &str = "XPX_TEST_STALE_ENVIRONMENT";
    if std::env::var_os(CHILD).is_none() {
        let project = Project::new();
        let name = std::thread::current().name().expect("test name").to_owned();
        let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args(["--exact", &name])
            .env(CHILD, "1")
            .env("VIRTUAL_ENV", project.0.join("missing"))
            .output()
            .expect("run stale environment test");
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{output:?}"
        );
        return;
    }
    let source = "import polars as pl\npl.DataFrame([[1, 2]], schema=['x', 'y'])\n";
    let path = Path::new("one.py");
    let mut opts = options();
    let result = check_source_with_options(source, path, &opts);
    assert!(result.io_error.is_none(), "{result:?}");
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.rule.name == "polars-dataframe-orient")
    );
    opts.python = std::env::var_os("VIRTUAL_ENV").map(PathBuf::from);
    let result = check_source_with_options(source, path, &opts);
    assert!(result.io_error.is_some(), "{result:?}");
}

#[test]
fn empty_project_root_uses_repository_even_from_a_subdirectory() {
    use ruff_db::system::{OsSystem, System, SystemPath};
    let project = Project::new();
    let subdir = project.0.join("scripts");
    fs::create_dir(&subdir).expect("scripts");
    let os = OsSystem::new(SystemPath::from_std_path(&subdir).expect("UTF-8 cwd"));
    let mut engine = super::Engine::new(None, &[]);
    engine.repository = Some(&project.0);
    let root = engine
        .project_root(&crate::Config::default(), &os)
        .expect("root");
    assert_eq!(
        root,
        os.canonicalize_path(SystemPath::from_std_path(&project.0).expect("UTF-8 root"))
            .expect("physical root")
    );
}

#[test]
fn typed_worker_panic_is_local_to_the_failing_file() {
    let project = Project::new();
    let files = [project.0.join("bad.py"), project.0.join("good.py")];
    let source = "import polars as pl\nobserve(pl.LazyFrame())\n";
    for path in &files {
        fs::write(path, source).expect("consumer");
    }
    let mut opts = options();
    opts.config = crate::Config::default_with_root(&project.0);
    super::install(2, || {
        let session = crate::Session::new(&opts, &files);
        let (bad, good) = rayon::join(
            || {
                session
                    .engine
                    .check(source, None, &files[0], &opts.config, |_| {
                        panic!("synthetic query cycle")
                    })
            },
            || crate::check_file_once(&files[1], &opts, &session),
        );
        let error = bad.io_error.expect("isolated failure");
        assert_eq!(error.path, files[0]);
        assert!(error.message.contains("synthetic query cycle"));
        assert_eq!(good.diagnostics.len(), 1, "{good:?}");
    })
    .expect("typed pool");
}

#[test]
fn package_adapter_does_not_shadow_absolute_or_break_relative_imports() {
    let project = Project::new();
    let pkg = project.0.join("pkg");
    fs::create_dir(&pkg).expect("package");
    fs::write(pkg.join("__init__.py"), "").expect("init");
    fs::write(pkg.join("polars.py"), "class LazyFrame: pass\n").expect("adapter");
    fs::write(
        pkg.join("factory.py"),
        "import polars as pl\nframe = pl.LazyFrame()\n",
    )
    .expect("factory");
    let script = pkg.join("run.py");
    fs::write(&script, "import polars as pl\nfrom .factory import frame\nobserve(pl.LazyFrame())\nobserve(frame)\n").expect("consumer");
    let mut opts = options();
    opts.config = crate::Config::default_with_root(&project.0);
    let result = crate::check_paths(&[script], &opts).expect("check package module");
    assert!(result.io_errors.is_empty(), "{:?}", result.io_errors);
    assert_eq!(result.diagnostics.len(), 2, "{result:?}");
}

#[test]
fn unsaved_package_module_is_listed_once_and_resolves_relative_imports() {
    use ruff_db::Db;
    let project = Project::new();
    let pkg = project.0.join("pkg");
    fs::create_dir(&pkg).expect("package");
    fs::write(pkg.join("__init__.py"), "").expect("init");
    fs::write(
        pkg.join("factory.py"),
        "import polars as pl\nframe = pl.LazyFrame()\n",
    )
    .expect("factory");
    let path = pkg.join("new_module.py");
    let source = "import polars\nfrom .factory import frame\nobserve(frame)\n";
    let mut opts = options();
    opts.config = crate::Config::default_with_root(&project.0);
    super::install(1, || {
        for saved in [false, true] {
            if saved {
                fs::write(&path, "pass\n").expect("on-disk version");
            }
            let session = crate::Session::new(&opts, &[]);
            let result = crate::check_python_source(source, &path, &opts.rule_set, &session);
            assert_eq!(result.diagnostics.len(), 1, "{result:?}");
            let db = session
                .engine
                .shared
                .get()
                .expect("typed check")
                .as_ref()
                .expect("database")
                .lock()
                .expect("handle");
            let file =
                ruff_db::system::SystemPath::from_std_path(db.buffer_path().expect("buffer"))
                    .expect("UTF-8");
            let entries = db
                .system()
                .read_directory(file.parent().expect("parent"))
                .expect("listing");
            assert_eq!(
                entries
                    .map(|entry| entry.expect("directory entry"))
                    .filter(|entry| entry.path() == file)
                    .count(),
                1
            );
        }
    })
    .expect("typed pool");
}

#[test]
fn external_project_shares_database_and_preserves_sibling_precedence() {
    let external = Project::new();
    let root = &external.0;
    fs::write(root.join("pyproject.toml"), "[project]\nname = \"ext\"\n").expect("pyproject");

    // Package modules under `src/pkg/` share one `(project, [src, root])` database,
    // while `src/utils.py` exports a non-LazyFrame value.
    let src = root.join("src");
    let pkg = src.join("pkg");
    fs::create_dir_all(&pkg).expect("pkg dir");
    fs::write(src.join("utils.py"), "frame = 42\n").expect("src utils");
    fs::write(pkg.join("__init__.py"), "").expect("init");
    fs::write(
        pkg.join("a.py"),
        "import polars as pl\nobserve(pl.LazyFrame())\n",
    )
    .expect("pkg a");
    fs::write(
        pkg.join("b.py"),
        "import polars as pl\nobserve(pl.LazyFrame())\n",
    )
    .expect("pkg b");

    // `scripts/run.py` must still prefer its sibling `scripts/utils.py` over `src/utils.py`,
    // matching `roots_for_system` precedence `[scripts, src, root]`.
    let scripts = root.join("scripts");
    fs::create_dir(&scripts).expect("scripts dir");
    fs::write(
        scripts.join("utils.py"),
        "import polars as pl\nframe = pl.LazyFrame()\n",
    )
    .expect("scripts utils");
    fs::write(
        scripts.join("run.py"),
        "import polars\nfrom utils import frame\nobserve(frame)\n",
    )
    .expect("scripts run");

    // A local shadowing module in `shadow/polars.py` stays in its own scope and isolated.
    let shadow = root.join("shadow");
    fs::create_dir(&shadow).expect("shadow dir");
    fs::write(shadow.join("polars.py"), "class LazyFrame: pass\n").expect("shadow polars");
    fs::write(
        shadow.join("run.py"),
        "import polars as pl\nobserve(pl.LazyFrame())\n",
    )
    .expect("shadow script");

    let opts = options();
    let files = crate::collect_python_files(std::slice::from_ref(root)).expect("collect files");
    super::install(1, || {
        let session = crate::Session::new(&opts, &files);
        let before = super::DBS.get();
        let mut hit_paths = Vec::new();
        for path in &files {
            let result = crate::check_file_once(path, &opts, &session);
            assert!(result.io_error.is_none(), "{result:?}");
            for diag in result.diagnostics {
                hit_paths.push(diag.path);
            }
        }
        hit_paths.sort();
        let mut expected = vec![scripts.join("run.py"), pkg.join("a.py"), pkg.join("b.py")];
        expected.sort();
        assert_eq!(hit_paths, expected, "unexpected diagnostics");
        // 3 scopes: `src/pkg/{a,b}` (shared 1 DB), `scripts/run.py` (1 DB), `shadow/run.py` (1 DB).
        assert_eq!(
            super::DBS.get() - before,
            3,
            "expected 1 DB per distinct source-roots scope"
        );
    })
    .expect("typed pool");
}
