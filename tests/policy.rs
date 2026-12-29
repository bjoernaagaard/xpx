use std::fs;
use std::path::Path;
use std::process::Command;

use xpx::config::{Config, TypeCheckMode};
use xpx::diagnostic::Diagnostic;
use xpx::registry::{RuleSet, Severity};

const CANONICAL: &str = r#"
[canonical-apis]
"math.erf" = "billing.distributions.erf"
"scipy.stats.norm" = { replacement = "billing.distributions.Normal", exclude = ["src/billing/legacy/**"] }
"#;

const IMPORTS: &str = r#"
[[policy]]
id = "internal"
kind = "ban-imports"
imports = ["billing.private", "db.*", "billing.rules.Hidden"]
allow = ["billing.private.allowed", "db.public.*"]
files = ["src/billing/**/*.py"]
exclude = ["src/billing/legacy/**"]
severity = "error"
message = "Use public entry points."
"#;

const KEYWORD: &str = r#"
[[policy]]
id = "solver"
kind = "ban-keyword"
keyword = "ver*"
value = false
callee = "billing.solver.run"
message = "Verify input."
"#;

fn parse(config: &str) -> Config {
    Config::parse_xpx_toml(config, Path::new("/project"), None).expect("valid policy")
}

fn run(config: &Config, path: &str, src: &str) -> Vec<Diagnostic> {
    let selectors = ["policy".to_owned(), "python/canonical-api".to_owned()];
    let rules = config
        .rule_set(
            config.select().or(Some(&selectors)),
            config.ignore().unwrap_or_default(),
            TypeCheckMode::Off,
        )
        .unwrap();
    let result =
        xpx::check_source_with_config(src, &config.project_root().join(path), &rules, config);
    assert!(result.syntax_error.is_none(), "{result:?}");
    assert!(result.diagnostics.iter().all(|d| d.fix.is_none()));
    result.diagnostics
}

fn lines(config: &Config, path: &str, src: &str) -> Vec<usize> {
    run(config, path, src)
        .iter()
        .map(|d| d.location.line.get())
        .collect()
}

#[test]
fn canonical_checks_explicit_imports_and_qualified_access_once_per_symbol() {
    let config = parse(CANONICAL);
    let src = "from scipy import stats as st\nx = st.norm.ppf(1)\nfrom math import erf as f\nf(2)\nst.norm(1)\n";
    for path in [
        "src/billing/report.py",
        "python/billing/report.py",
        "billing/report.py",
        "billing/distributions_extra.py",
    ] {
        let hits = run(&config, path, src);
        assert_eq!(hits.len(), 2, "{path}: {hits:?}");
        assert_eq!(&src[hits[0].range], "st.norm");
        assert_eq!(&src[hits[1].range], "erf as f");
        assert!(hits[0].message.contains("billing.distributions.Normal"));
        assert_eq!(hits[0].severity, Severity::Warning);
    }
    for path in [
        "src/billing/distributions.py",
        "billing/distributions/__init__.py",
        "src/billing/distributions/deeper/impl.py",
        "billing/tests/use.py",
        "billing/conftest.py",
        "billing/test_report.py",
        "billing/report_test.py",
        "src/other/billing/report.py",
    ] {
        assert!(run(&config, path, src).is_empty(), "{path}");
    }
    assert_eq!(lines(&config, "src/billing/legacy/use.py", src), [3]);
    assert_eq!(
        lines(
            &config,
            "billing/mod.py",
            "import scipy.stats\nscipy.stats.norm()"
        ),
        [2]
    );
    assert_eq!(
        lines(&config, "billing/mod.py", "import math as m\nf = m.erf\n"),
        [2]
    );
}

#[test]
fn ambiguous_shadowed_escaped_and_modified_imports_are_not_resolved() {
    let config = parse(CANONICAL);
    for src in [
        "import math as m\ndef f(m): return m.erf(1)",
        "import math as m\nm = other\nm.erf(1)",
        "import math as m\nfrom other import *\nm.erf(1)",
        "if flag:\n    import math as m\nm.erf(1)",
        "import math as m\nimport other as m\nm.erf(1)",
        "import math as m\ndef run(): return m.erf(1)\nm.erf = f",
        "import math as m\nsetattr(m, name, f)\nm.erf(1)",
        "import math as m\nm.__dict__['erf'] = f\nm.erf(1)",
        "import math as m\na = m\na.erf = f\nm.erf(1)",
        "import math as m\nalias, = (m,)\nalias.erf = replacement\nm.erf(1)",
        "import math as m\nmutate([{'mod': m}])\nm.erf(1)",
        "import math as m\nalias = m if cond else other\nalias.erf = f\nm.erf(1)",
        "import math as m\nmutate(obj=m)\nm.erf(1)",
        "import math as m\nfrom builtins import setattr as put\nput(m, name, f)\nm.erf(1)",
        "from math import *\nerf(1)",
        "import scipy.linalg as la\nla.norm(1)",
        "import math as m\ngetattr(m, 'erf')(1)",
        "import math as m\n[m.erf(1) for m in other]",
        "import math as m\ndef f():\n    m.erf(1)\n    m = other",
    ] {
        assert!(run(&config, "billing/use.py", src).is_empty(), "{src}");
    }
}

#[test]
fn import_boundaries_resolve_relative_modules_symbols_allow_and_exclude() {
    let config = parse(IMPORTS);
    let src = "import billing.private as p\nfrom .. import private as q\nfrom ..private import allowed, denied as d\nfrom billing.rules import Hidden, Public\nfrom ... import private\nimport db.public.ok, db.bad\nfrom db.public import safe\n";
    for path in ["src/billing/pay/io.py", "src/billing/pay/__init__.py"] {
        let hits = run(&config, path, src);
        let spans: Vec<_> = hits.iter().map(|d| &src[d.range]).collect();
        assert_eq!(
            spans,
            [
                "billing.private as p",
                "private as q",
                "denied as d",
                "Hidden",
                "db.bad"
            ]
        );
        assert!(
            hits.iter()
                .all(|d| d.severity == Severity::Error && d.rule.id == "policy/internal")
        );
    }
    for path in ["src/billing/legacy/io.py", "billing/use.py", "tests/use.py"] {
        assert!(run(&config, path, src).is_empty());
    }
}

#[test]
fn keyword_filter_requires_a_known_callee_and_exact_typed_values() {
    let config = parse(KEYWORD);
    let path = "src/billing/use.py";
    for import in [
        "from .solver import run as solve",
        "from billing.solver import run as solve",
    ] {
        let src = format!(
            "{import}\nsolve(verify=False)\nsolve(verify=0)\nsolve(verify='false')\nsolve(verify=flag)\nsolve(**kw)\nother(verify=False)\nalias = solve\nalias(verify=False)\n"
        );
        assert_eq!(lines(&config, path, &src), [2]);
    }
    assert_eq!(
        lines(
            &config,
            path,
            "import billing.solver as s\ns.run(verify=False)\n"
        ),
        [2]
    );
    for src in [
        "from billing import solver as s\ns.run = other\ns.run(verify=False)",
        "from billing.solver import run\ndef f(run): run(verify=False)",
        "import billing.solver as s\nmutate(s)\ns.run(verify=False)",
        "import billing.solver as s\nmodules = {s}\ns.run(verify=False)",
        "get_solver().run(verify=False)",
    ] {
        assert!(run(&config, path, src).is_empty(), "{src}");
    }
    for (field, lines_expected) in [
        ("value = 1", vec![1]),
        ("value = -2", vec![3]),
        ("value = 'a.*'", vec![4]),
        ("regex = '^a.*$'", vec![4, 5]),
        ("value = true", vec![2]),
    ] {
        let raw = format!(
            "[[policy]]\nid='typed'\nkind='ban-keyword'\nkeyword='k'\nmessage='typed'\n{field}"
        );
        let src = "f(k=1)\nf(k=True)\nf(k=-2)\nf(k='a.*')\nf(k='abc')\nf(k=1.0)\nf(k=f'a{a}')\nf(k=b'abc')\nf(k=unknown)\n";
        assert_eq!(lines(&parse(&raw), path, src), lines_expected, "{field}");
    }
}

#[test]
fn definitions_match_name_base_or_both_and_skip_owner() {
    let config = parse(
        r#"
[[policy]]
id = "models"
kind = "forbid-definitions"
name = "*Model"
base = "billing.models.Base"
owner = "src/billing/models"
message = "Keep models together."
[[policy]]
id = "factory"
kind = "forbid-definitions"
name = "make_*"
exclude = ["src/billing/models/**"]
message = "Keep factories together."
[[policy]]
id = "subclasses"
kind = "forbid-definitions"
base = "billing.other.Mixin"
owner = "src/billing/models/**"
message = "Keep subclasses together."
"#,
    );
    let src = "from .models import Base as B\nfrom billing import other as o\nclass OrderModel(B[int]): pass\nclass Other(B): pass\nclass SimpleModel: pass\nclass C(o.Mixin): pass\ndef make_x(): pass\nasync def make_y(): pass\n";
    assert_eq!(lines(&config, "src/billing/io.py", src), [3, 6, 7, 8]);
    assert!(run(&config, "src/billing/models/core.py", src).is_empty());
}

#[test]
fn config_aware_suppression_selection_and_severity() {
    let config = parse(&format!(
        "select=['policy/internal']\n[rules]\n'policy/internal'='hint'\n[per-file-ignores]\n'src/billing/skip.py'=['policy/internal']\n{IMPORTS}"
    ));
    let src = "import billing.private  # xpx: ignore[policy/internal]\nimport db.bad\n# xpx: ignore[policy/bootstrap]\n# xpx: ignore[policy/internal]\n";
    let hits = run(&config, "src/billing/io.py", src);
    assert_eq!(hits[0].severity, Severity::Hint);
    assert_eq!(hits[0].location.line.get(), 2);
    assert_eq!(
        hits.iter().map(|d| d.rule.id).collect::<Vec<_>>(),
        [
            "policy/internal",
            "xpx/invalid-suppression",
            "xpx/unused-suppression"
        ]
    );
    for path in ["src/billing/skip.py", "src/billing/legacy/io.py"] {
        let hits = run(&config, path, src);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].rule.id, "xpx/invalid-suppression");
    }
    let empty = parse("");
    assert_eq!(
        run(&empty, "x.py", "# xpx: ignore[policy/internal]")[0]
            .rule
            .id,
        "xpx/invalid-suppression"
    );
    let file = Path::new("/project/src/billing/io.py");
    assert_eq!(
        xpx::check_source_with_config("import db.bad", file, &RuleSet::default(), &config)
            .diagnostics
            .len(),
        1
    );
}

#[test]
fn reload_reuses_metadata_but_not_messages_or_matchers() {
    let first = parse(IMPORTS);
    let second = parse(
        &IMPORTS
            .replace("db.*", "other.*")
            .replace("Use public entry points.", "Updated."),
    );
    assert!(std::ptr::eq(
        first.policy_rule("policy/internal").unwrap(),
        second.policy_rule("policy/internal").unwrap()
    ));
    let hits = run(
        &second,
        "src/billing/io.py",
        "import db.bad\nimport other.bad",
    );
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].message, "Updated.");
}

#[test]
fn invalid_configurations_are_rejected() {
    for raw in [
        "select=['policy/unknown']".to_owned(),
        "[canonical-apis]\n'bad'='billing.lib.good'".to_owned(),
        "[canonical-apis]\n'math.erf'={replacement='bad name.bad'}".to_owned(),
        format!("{IMPORTS}{IMPORTS}"),
        IMPORTS.replace("id = \"internal\"", "id = \"bad/id\""),
        IMPORTS.replace("src/billing/**/*.py", "/absolute/**"),
        IMPORTS.replace("src/billing/**/*.py", "."),
        IMPORTS.replace("src/billing/**/*.py", "src/./billing/**"),
        IMPORTS.replace("src/billing/**/*.py", "src//billing/**"),
        IMPORTS.replace("src/billing/legacy/**", "./"),
        IMPORTS.replace("billing.private\",", "[broken\","),
        IMPORTS.replace("src/billing/**/*.py", "src/../other/**"),
        IMPORTS.replace("src/billing/legacy/**", "../outside.py"),
        IMPORTS.replace("[\"src/billing/**/*.py\"]", "[]"),
        KEYWORD.replace("false", "0.5"),
        KEYWORD.replace("false", "[true]"),
        KEYWORD.replace("value = false", "regex = '['"),
        KEYWORD.replace("value = false", "regex = 42"),
        format!("{KEYWORD}regex = 'false'"),
        format!("{KEYWORD}typo = true"),
        KEYWORD.replace("ban-keyword", "unknown"),
    ] {
        assert!(
            Config::parse_xpx_toml(&raw, Path::new("/project"), None).is_err(),
            "{raw}"
        );
    }
}

#[test]
fn check_cli_supports_policy_selectors_formats_and_fail_on() {
    let root = std::env::temp_dir().join(format!("xpx-policy-{}", std::process::id()));
    fs::create_dir_all(root.join("src/billing")).unwrap();
    fs::write(
        root.join("pyproject.toml"),
        format!("{CANONICAL}{IMPORTS}{KEYWORD}")
            .replace("[canonical-apis]", "[tool.xpx.canonical-apis]")
            .replace("[[policy]]", "[[tool.xpx.policy]]"),
    )
    .unwrap();
    let file = "src/billing/use.py";
    fs::write(root.join(file), "import billing.private\n").unwrap();
    let cli = |args: &[&str], exit: i32| cli(&root, args, exit);
    for format in ["pretty", "concise", "json", "sarif"] {
        let out = cli(
            &[
                "check",
                file,
                "--select",
                "policy/internal",
                "--format",
                format,
                "--fail-on",
                "policy/internal",
            ],
            1,
        );
        assert!(out.contains("policy/internal") && out.contains("Use public entry points."));
        if format == "json" {
            let json: serde_json::Value = serde_json::from_str(&out).unwrap();
            assert_eq!(json[0]["pack"], "policy");
            assert_eq!(json[0]["severity"], "error");
        } else if format == "sarif" {
            let json: serde_json::Value = serde_json::from_str(&out).unwrap();
            assert_eq!(json["runs"][0]["results"][0]["ruleId"], "policy/internal");
        }
    }
    cli(
        &[
            "check",
            file,
            "--select",
            "policy",
            "--ignore",
            "policy/internal",
        ],
        0,
    );
    cli(
        &[
            "check",
            file,
            "--select",
            "policy",
            "--fail-on",
            "policy/solver",
        ],
        0,
    );
    cli(
        &["check", file, "--select", "policy", "--fail-on", "error"],
        1,
    );
    for flag in ["--select", "--ignore", "--fail-on"] {
        cli(&["check", file, flag, "policy/absent"], 2);
    }
    let snippet = "import math as m\nm.erf(1)";
    for (path, expected, exit) in [
        ("src/billing/use.py", "python/canonical-api", 0),
        ("src/billing/distributions.py", "none", 0),
        ("src/billing/use.py", "none", 1),
        ("src/billing/use.py", "policy/bad", 2),
    ] {
        cli(
            &[
                "policy",
                "test",
                "--path",
                path,
                "--snippet",
                snippet,
                "--expect",
                expected,
            ],
            exit,
        );
    }
    cli(
        &[
            "policy",
            "test",
            "--path",
            file,
            "--snippet",
            "oops(",
            "--expect",
            "none",
        ],
        2,
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn explicit_imports_survive_escapes_and_include_the_imported_module() {
    let path = "billing/use.py";
    let config = parse(CANONICAL);
    assert_eq!(
        lines(
            &config,
            path,
            "from math import erf\nimport math\nlog(math)"
        ),
        [1]
    );
    assert_eq!(
        lines(
            &config,
            path,
            "import math\nmath.erf(1)\nlog(math)\nfrom math import erf"
        ),
        [4]
    );
    let config = parse("[canonical-apis]\n'urllib.request' = 'billing.http.client'");
    assert_eq!(
        lines(&config, path, "from urllib.request import urlopen, Request"),
        [1]
    );
}

#[test]
fn root_owners_exempt_only_the_implementation_and_files_can_select_other_packages() {
    let src = "from math import erf";
    let config = parse("[canonical-apis]\n'math.erf' = 'billing.erf'");
    for path in ["billing.py", "src/billing/__init__.py", "src/other/use.py"] {
        assert!(run(&config, path, src).is_empty(), "{path}");
    }
    assert_eq!(lines(&config, "billing/use.py", src), [1]);
    let config = parse(
        "[canonical-apis]\n'math.erf' = {replacement='billing.erf', files=['apps/**', 'scripts/**']}",
    );
    assert_eq!(lines(&config, "apps/other/use.py", src), [1]);
    assert!(run(&config, "scripts/tests/use.py", src).is_empty());
    assert!(run(&config, "billing/use.py", src).is_empty());
}

#[test]
fn path_globs_distinguish_anchored_patterns_and_basenames() {
    let src = "import billing.private";
    let config = parse(
        &IMPORTS
            .replace("src/billing/**/*.py", "*.py")
            .replace("src/billing/legacy/**", "ignore.py"),
    );
    assert_eq!(lines(&config, "src/nested/use.py", src), [1]);
    assert!(run(&config, "src/nested/ignore.py", src).is_empty());
    let anchored = parse(&IMPORTS.replace("src/billing/**/*.py", "./*.py"));
    assert_eq!(lines(&anchored, "use.py", src), [1]);
    assert!(run(&anchored, "src/nested/use.py", src).is_empty());
}

#[test]
fn class_base_filters_ignore_type_parameters_and_escaped_modules() {
    let config = parse(
        "[[policy]]\nid='bases'\nkind='forbid-definitions'\nbase='pkg.Base'\nmessage='owned'",
    );
    let path = "src/billing/io.py";
    assert_eq!(
        lines(
            &config,
            path,
            "from pkg import Base\nclass C[Base](Base): pass\nclass D[T](Base): pass"
        ),
        [3]
    );
    assert!(
        run(
            &config,
            path,
            "import pkg\nalias, = [pkg]\nalias.Base = X\nclass C(pkg.Base): pass"
        )
        .is_empty()
    );
}

fn cli(root: &Path, args: &[&str], code: i32) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_xpx"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(code), "{args:?} {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn policy_baselines_honor_overrides_selection_and_pruning() {
    let root = std::env::temp_dir().join(format!("xpx-policy-base-{}", std::process::id()));
    fs::create_dir_all(root.join("src/billing")).unwrap();
    fs::write(
        root.join("src/billing/report.py"),
        "import billing.private\n",
    )
    .unwrap();
    fs::write(root.join("xpx.toml"), IMPORTS).unwrap();
    cli(
        &root,
        &[
            "check",
            "--write-baseline",
            "base.json",
            "--select",
            "policy",
        ],
        0,
    );
    fs::write(
        root.join("xpx.toml"),
        format!("{IMPORTS}\n[rules]\n'policy/internal'='warning'"),
    )
    .unwrap();
    for (selector, count) in [("policy/internal", 1), ("python", 0)] {
        let out = cli(
            &root,
            &[
                "check",
                "--baseline",
                "base.json",
                "--format",
                "json",
                "--prune-baseline",
                "--select",
                selector,
            ],
            0,
        );
        let report: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            report["summary"],
            serde_json::json!({"new":0,"unchanged":count,"resolved":0})
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn fail_on_must_target_an_enabled_visible_policy() {
    let root = std::env::temp_dir().join(format!("xpx-policy-fail-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("xpx.toml"),
        format!("{IMPORTS}{KEYWORD}\n[rules]\n'policy/internal'='info'"),
    )
    .unwrap();
    for extra in [
        ["--min-severity", "warning"],
        ["--select", "policy/solver"],
        ["--ignore", "policy/internal"],
    ] {
        cli(
            &root,
            &["check", "--fail-on", "policy/internal", extra[0], extra[1]],
            2,
        );
    }
    cli(
        &root,
        &[
            "check",
            "--fail-on",
            "policy/internal",
            "--min-severity",
            "info",
        ],
        0,
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn policy_test_validates_paths_and_expected_ids_before_reporting() {
    let root = std::env::temp_dir().join(format!("xpx-policy-path-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("xpx.toml"), CANONICAL).unwrap();
    let test = |path, snippet, expect, exit| {
        cli(
            &root,
            &[
                "policy",
                "test",
                "--config",
                "xpx.toml",
                "--path",
                path,
                "--snippet",
                snippet,
                "--expect",
                expect,
            ],
            exit,
        )
    };
    assert_eq!(
        test("billing/use.py", "from math import erf", "policy/bad", 2),
        ""
    );
    test(
        "billing/use.py",
        "# xpx: ignore[policy/absent]",
        "xpx/invalid-suppression",
        0,
    );
    test(
        "billing/use.py",
        "# xpx: ignore[python/canonical-api]",
        "xpx/unused-suppression",
        0,
    );
    for path in ["../outside.py", "sub/../../outside.py", "/outside.py"] {
        test(path, "", "none", 2);
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.parent().unwrap(), root.join("link")).unwrap();
        test("link/virtual.py", "", "none", 2);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn any_stable_matching_base_reports_the_definition_once() {
    let config =
        parse("[[policy]]\nid='bases'\nkind='forbid-definitions'\nbase='*.Base'\nmessage='owned'");
    for (mutation, expected) in [
        ("", vec![3]),
        ("mutate(a)", vec![3]),
        ("mutate(b)", vec![3]),
        ("mutate(a, b)", vec![]),
    ] {
        let src = format!("import a, b\n{mutation}\nclass C(a.Base, b.Base): pass");
        assert_eq!(lines(&config, "billing/use.py", &src), expected, "{src}");
    }
}

#[test]
fn module_references_escape_through_defaults_returns_yields_and_match_subjects() {
    let config = parse(CANONICAL);
    for stmt in [
        "class C(Base, mod=m): pass",
        "def patch(alias=m): alias.erf = f",
        "def patch(*, alias=m): alias.erf = f",
        "def expose(): return m",
        "def expose(): yield m",
        "def expose(): yield from m",
        "expose = lambda: m",
        "expose = lambda alias=m: alias",
        "match m:\n    case alias: alias.erf = f",
        "alias = other if cond else m",
    ] {
        let src = format!("import math as m\n{stmt}\nm.erf(1)");
        assert!(run(&config, "billing/use.py", &src).is_empty(), "{src}");
    }
}

#[test]
fn a_conditional_test_alone_does_not_expose_a_module() {
    let src = "import math as m\nx = 1 if m else 0\nm.erf(1)";
    assert_eq!(lines(&parse(CANONICAL), "billing/use.py", src), [3]);
}

#[cfg(unix)]
#[test]
fn policy_test_discovers_from_the_invocation_directory_before_resolving_virtual_paths() {
    let root = std::env::temp_dir().join(format!("xpx-policy-discover-{}", std::process::id()));
    let project = root.join("project");
    let other = root.join("other");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(&other).unwrap();
    fs::write(project.join("xpx.toml"), CANONICAL).unwrap();
    fs::write(other.join("xpx.toml"), IMPORTS).unwrap();
    std::os::unix::fs::symlink(&other, project.join("link")).unwrap();
    let virtual_root = project.join("link/missing");
    let config = Config::default_with_root(&virtual_root);
    assert_eq!(
        config
            .policy_test_path(Path::new("pkg/virtual.py"))
            .unwrap(),
        virtual_root.join("pkg/virtual.py")
    );
    let output = cli(
        &project,
        &[
            "policy",
            "test",
            "--path",
            "link/virtual.py",
            "--snippet",
            "",
            "--expect",
            "none",
        ],
        2,
    );
    assert_eq!(output, "");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn canonical_api_suppressions_apply_before_deduplication() {
    let config = parse(CANONICAL);
    let path = "billing/use.py";
    let src = "import math\nmath.erf(1)  # xpx: ignore[python/canonical-api]\nmath.erf(2)";
    let hits = run(&config, path, src);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].rule.id, "python/canonical-api");
    assert_eq!(hits[0].location.line.get(), 3);
    let src = "import math\nmath.erf(1)\nfrom math import erf\nmath.erf(2)";
    assert_eq!(lines(&config, path, src), [3]);
    let src = "import math\nfrom math import erf  # xpx: ignore[python/canonical-api]\nmath.erf(1)\nmath.erf(2)  # xpx: ignore[python/canonical-api]\nmath.erf(3)";
    assert_eq!(lines(&config, path, src), [3]);
    let src = "import math\nmath.erf(1)  # xpx: ignore[python/canonical-api]\nmath.erf(2)  # xpx: ignore[python/canonical-api]";
    assert!(run(&config, path, src).is_empty());
}

#[test]
fn canonical_api_baselines_distinguish_qualified_symbols_with_identical_import_spans() {
    let root = std::env::temp_dir().join(format!("xpx-canonical-base-{}", std::process::id()));
    fs::create_dir_all(root.join("billing")).unwrap();
    let file = root.join("billing/use.py");
    fs::write(
        root.join("xpx.toml"),
        "[canonical-apis]\n'math.sqrt'='billing.lib.sqrt'\n'cmath.sqrt'='billing.lib.sqrt'",
    )
    .unwrap();
    fs::write(&file, "from math import sqrt\n").unwrap();
    cli(
        &root,
        &[
            "check",
            "--write-baseline",
            "base.json",
            "--select",
            "python/canonical-api",
        ],
        0,
    );
    let compare = |exit| {
        let out = cli(
            &root,
            &[
                "check",
                "--baseline",
                "base.json",
                "--select",
                "python/canonical-api",
                "--format",
                "json",
            ],
            exit,
        );
        serde_json::from_str::<serde_json::Value>(&out).unwrap()
    };
    fs::write(
        root.join("xpx.toml"),
        "[canonical-apis]\n'math.sqrt'='billing.lib.other'\n'cmath.sqrt'='billing.lib.sqrt'",
    )
    .unwrap();
    assert_eq!(compare(0)["summary"]["unchanged"], 1);
    fs::write(&file, "from cmath import sqrt\n").unwrap();
    let report = compare(1);
    assert_eq!(
        report["summary"],
        serde_json::json!({"new":1,"unchanged":0,"resolved":1})
    );
    assert_eq!(report["diagnostics"][0]["column"], 19);
    assert!(
        report["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("cmath.sqrt")
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn boolean_tests_do_not_expose_modules_but_boolean_values_can() {
    let config = parse(CANONICAL);
    for stmt in [
        "if m and ready: pass",
        "if (m and ready) or done: pass",
        "while m or ready: break",
        "assert m and ready",
        "ok = not (m and ready)",
        "value = 1 if m and ready else 0",
    ] {
        let src = format!("import math as m\n{stmt}\nm.erf(1)");
        assert_eq!(lines(&config, "billing/use.py", &src), [3], "{src}");
    }
    for stmt in [
        "alias = ready and m",
        "if mutate(m or other): pass",
        "assert ready, m or other",
    ] {
        let src = format!("import math as m\n{stmt}\nm.erf(1)");
        assert!(run(&config, "billing/use.py", &src).is_empty(), "{src}");
    }
}

#[test]
fn policy_comparisons_distinguish_resolved_targets_with_identical_spans() {
    let root = std::env::temp_dir().join(format!("xpx-policy-targets-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let config = r#"
[[policy]]
id = "internal"
kind = "ban-imports"
imports = ["a.private.*", "b.private.*"]
message = "Use public entry points."
"#;
    fs::write(
        root.join("xpx.toml"),
        format!(
            "{config}{}",
            KEYWORD.replace("billing.solver.run", "*.solver.run")
        ),
    )
    .unwrap();
    let cases = [
        ("client.py", "from a.private import Client\n", 0),
        ("star.py", "from a.private import *\n", 0),
        (
            "keyword.py",
            "import a.solver as s\ns.run(verify=False)\n",
            0,
        ),
        (
            "multiple.py",
            "from a.private import Client\nfrom a.private import Other\n",
            1,
        ),
    ];
    for (path, source, _) in cases {
        fs::write(root.join(path), source).unwrap();
    }
    for args in [
        &["init", "-q"][..],
        &["add", "."],
        &["commit", "-qm", "base"],
    ] {
        let output = Command::new("git")
            .current_dir(&root)
            .args([
                "-c",
                "user.name=xpx",
                "-c",
                "user.email=xpx@example.org",
                "-c",
                "commit.gpgSign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
    cli(
        &root,
        &[
            "check",
            "--write-baseline",
            "base.json",
            "--select",
            "policy",
        ],
        0,
    );
    for (path, source, unchanged) in cases {
        fs::write(root.join(path), source.replacen("a.", "b.", 1)).unwrap();
        for [flag, base] in [["--baseline", "base.json"], ["--since", "HEAD"]] {
            let out = cli(
                &root,
                &[
                    "check", flag, base, "--select", "policy", "--format", "json", path,
                ],
                1,
            );
            let report: serde_json::Value = serde_json::from_str(&out).unwrap();
            assert_eq!(
                report["summary"],
                serde_json::json!({"new":1,"unchanged":unchanged,"resolved":1}),
                "{flag} {path}"
            );
            assert_eq!(report["diagnostics"].as_array().unwrap().len(), 1);
        }
    }
    fs::remove_dir_all(root).unwrap();
}
