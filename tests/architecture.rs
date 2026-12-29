use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use xpx::config::Config;

struct Project(PathBuf);

impl Project {
    fn new(name: &str, config: &str) -> Self {
        let root = std::env::temp_dir().join(format!("xpx-{name}-{}", std::process::id()));
        fs::create_dir_all(root.join("src/pkg")).unwrap();
        fs::write(root.join("pyproject.toml"), config).unwrap();
        let project = Self(root);
        project.write("__init__.py", "");
        project
    }

    fn write(&self, file: &str, source: &str) {
        fs::write(self.0.join("src/pkg").join(file), source).unwrap();
    }

    fn check(&self, args: &[&str], code: i32) -> Output {
        let output = Command::new(env!("CARGO_BIN_EXE_xpx"))
            .current_dir(&self.0)
            .arg("check")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        output
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn rejects_malformed_contracts_and_conflicting_policy_ids() {
    for contract in [
        "",
        "unknown = true",
        "layers = ['a']",
        "layers = ['a', 'a.b']",
        "layers = ['a', 'bad..name']",
        "layers = ['a', 'class']",
        "forbidden = [{from = [], to = ['b']}]",
        "forbidden = [{from = ['a'], to = ['b'], allow = true}]",
        "forbidden = [{from = ['a']}]",
        "forbidden = [[['a'], ['b']]]",
        "layers = ['a', 'b']\n[[policy]]\nid='layers'\nkind='ban-imports'\nimports=['a']\nmessage='bad'",
    ] {
        let input = format!("[architecture]\n{contract}");
        assert!(
            Config::parse_xpx_toml(&input, Path::new("/project"), None).is_err(),
            "{input}"
        );
    }
}

#[test]
fn disabled_graph_warns_without_disabling_local_policies() {
    let project = Project::new(
        "contracts-off",
        r#"
[tool.xpx.architecture]
layers = ["pkg.api", "pkg.core"]

[[tool.xpx.policy]]
id = "internal"
kind = "ban-imports"
imports = ["pkg.api"]
message = "Use public entry points."
"#,
    );
    project.write("api.py", "");
    project.write("core.py", "import pkg.api  # xpx: ignore[policy/layers]\n");
    let mut args = vec![
        "--select",
        "policy",
        "--format",
        "json",
        "--fail-on",
        "policy/layers",
    ];
    if cfg!(feature = "typed") {
        args.extend(["--type-check", "off"]);
    }
    let output = project.check(&args, 0);
    let warning = String::from_utf8(output.stderr).unwrap();
    assert!(
        warning.contains("architecture")
            && warning.contains(if cfg!(feature = "typed") {
                "--type-check off"
            } else {
                "xpx-typed"
            }),
        "{warning}"
    );
    let hits: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0]["rule"], "policy/internal");
}

#[cfg(feature = "typed")]
#[test]
fn transitive_forbidden_chain_is_stable_across_workers_cycles_and_diamonds() {
    let project = Project::new(
        "contracts-graph",
        r#"
[tool.xpx]
select = ["policy/forbidden"]
[tool.xpx.architecture]
forbidden = [{from = ["pkg.core"], to = ["pkg.api"]}]
"#,
    );
    project.write("core.py", "from . import bridge\nfrom . import alt\n");
    project.write("bridge.py", "from . import core\nfrom . import middle\n");
    project.write("alt.py", "import pkg.middle as m\n");
    project.write("middle.py", "def lazy():\n    from .api import function\n");
    project.write("api.py", "def function(): pass\n");
    let serial = project.check(
        &[
            "--jobs",
            "1",
            "--format",
            "json",
            "--fail-on",
            "policy/forbidden",
        ],
        1,
    );
    let parallel = project.check(
        &["--jobs", "4", "--format", "json", "--fail-on", "error"],
        0,
    );
    assert_eq!(serial.stdout, parallel.stdout);
    let hits: Vec<serde_json::Value> = serde_json::from_slice(&serial.stdout).unwrap();
    assert_eq!(hits.len(), 1, "{hits:?}");
    let hit = &hits[0];
    assert_eq!(hit["rule"], "policy/forbidden");
    assert_eq!(hit["line"], 1);
    assert_eq!(hit["column"], 15);
    let chain = "pkg.core -> pkg.bridge -> pkg.middle -> pkg.api";
    assert!(hit["message"].as_str().unwrap().ends_with(chain));
    let evidence = hit["evidence"].as_array().unwrap();
    assert_eq!(evidence.len(), 3);
    assert!(evidence[1]["path"].as_str().unwrap().ends_with("bridge.py"));
    assert_eq!(evidence[1]["location"]["line"], 2);
    assert!(evidence[2]["path"].as_str().unwrap().ends_with("middle.py"));
    for format in ["pretty", "concise", "sarif", "github"] {
        let output = project.check(&["src/pkg/core.py", "--format", format], 1);
        assert!(
            String::from_utf8_lossy(&output.stdout).contains(chain),
            "{format}: {output:?}"
        );
    }
}

#[cfg(feature = "typed")]
#[test]
fn layers_allow_downward_imports_and_honor_severity_and_suppressions() {
    let project = Project::new("contracts-layers", "");
    fs::write(
        project.0.join("xpx.toml"),
        r#"
select = ["policy"]
[architecture]
layers = ["pkg.api", "pkg.core", "pkg.legacy"]
[rules]
"policy/layers" = "error"
[per-file-ignores]
"legacy.py" = ["policy/layers"]
"#,
    )
    .unwrap();
    project.write("api.py", "import pkg.core\n");
    project.write("core.py", "import pkg.api_extra\nimport pkg.api\n");
    project.write("api_extra.py", "");
    project.write("legacy.py", "import pkg.api\n");
    let output = project.check(&["--format", "json", "--fail-on", "error"], 1);
    let hits: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0]["rule"], "policy/layers");
    assert_eq!(hits[0]["severity"], "error");
    assert_eq!(hits[0]["line"], 2);
    assert!(
        hits[0]["message"]
            .as_str()
            .unwrap()
            .ends_with("pkg.core -> pkg.api")
    );
    project.check(&["--ignore", "policy/layers"], 0);
    project.write("core.py", "import pkg.api  # xpx: ignore[policy/layers]\n");
    project.check(&[], 0);
}

#[cfg(feature = "typed")]
#[test]
fn distinguishes_package_globals_from_submodules_and_follows_empty_star_imports() {
    let project = Project::new(
        "contracts-globals",
        r#"
[tool.xpx]
select = ["policy"]
[tool.xpx.architecture]
layers = ["pkg.api", "pkg.core"]
"#,
    );
    project.write("__init__.py", "api = 1\n");
    project.write("api.py", "");
    project.write("core.py", "from pkg import api\n");
    project.check(&[], 0);
    project.write("core.py", "from pkg import bridge\n");
    project.write("bridge.py", "from pkg.api import *\n");
    let output = project.check(&["--format", "concise"], 1);
    assert!(String::from_utf8_lossy(&output.stdout).contains("pkg.core -> pkg.bridge -> pkg.api"));
}

#[cfg(feature = "typed")]
#[test]
fn dotted_symbol_alias_requires_a_proven_workspace_binding() {
    let project = Project::new(
        "workspace-alias",
        "[tool.xpx]\nselect = ['untangle/dotted-symbol-alias']\n",
    );
    project.write(
        "api.py",
        "def function(): pass\nvalue = 1\ndeclared: int\nif flag:\n    uncertain = 2\n",
    );
    project.write(
        "use.py",
        r"from pkg import api
alias = api.function
_private = api.function
CONSTANT = api.function
typed: int = api.value
missing = api.missing
declared = api.declared
from . import api as short
ref = short.value
import os
cwd = os.getcwd
import alembic.context
config = alembic.context.config
uncertain = api.uncertain
def inner():
    local = api.function
if flag:
    conditional = api.function
",
    );
    let alias = "import pkg.api\ndotted = pkg.api.function\n";
    project.write("__init__.py", alias);
    project.write("test_alias.py", alias);
    project.write(
        "shadow.py",
        "import pkg.api as m\nm = other\nold = m.function\n",
    );
    let output = project.check(&["--format", "json"], 1);
    let hits: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(hits.len(), 2, "{hits:?}");
    for (hit, line) in hits.iter().zip([2, 9]) {
        assert_eq!(hit["rule"], "untangle/dotted-symbol-alias");
        assert!(hit["path"].as_str().unwrap().ends_with("use.py"));
        assert_eq!(hit["line"], line);
        assert_eq!(hit["fixable"], false);
        assert!(
            hit["evidence"][0]["path"]
                .as_str()
                .unwrap()
                .ends_with("api.py")
        );
    }
    assert_eq!(hits[0]["evidence"][0]["location"]["line"], 1);
    assert_eq!(hits[0]["evidence"][0]["location"]["column"], 5);
    assert_eq!(hits[1]["evidence"][0]["location"]["line"], 2);
}
