use std::fs;
use std::path::Path;
use std::process::Command;

use xpx::diagnostic::apply_fixes;
use xpx::registry::RuleSet;

fn baseline_rule_set() -> RuleSet {
    RuleSet::from_selectors(
        &[
            "arch/reindex-is-default".to_string(),
            "pandas/apply-pd-series".to_string(),
        ],
        &[],
    )
    .expect("baseline rule selectors must be valid")
}

#[test]
fn arch_reindex_is_default_handles_fit_fix_and_safe_edits() {
    let source = "\
from arch import arch_model

def run(y):
    am = arch_model(y)
    res = am.fit(disp=\"off\")
    fixed_res = am.fix([0.1, 0.1, 0.8])
    a = res.forecast(horizon=3, reindex=False)
    b = fixed_res.forecast(reindex=False, horizon=3)
    c = res.forecast(horizon=3, reindex=True)
    return a, b, c
";

    let rule_set = baseline_rule_set();
    let result = xpx::check_source(source, Path::new("sample.py"), &rule_set);
    assert!(result.syntax_error.is_none());
    let lines: Vec<usize> = result
        .diagnostics
        .iter()
        .map(|d| d.location.line.get())
        .collect();
    assert_eq!(lines, vec![7, 8]);

    let (fixed, count) = apply_fixes(source, &result.diagnostics, false);
    assert_eq!(count, 2);
    let after = xpx::check_source(&fixed, Path::new("sample.py"), &rule_set);
    assert!(after.syntax_error.is_none());
    assert!(after.diagnostics.is_empty());
}

#[test]
fn semantic_scoping_blocks_false_positives_across_edge_cases() {
    let cases = [
        // Relative import must not match external arch package
        "from .arch import arch_model\narch_model(y).forecast(reindex=False)\n",
        // Lambda parameter shadows arch model
        "from arch import arch_model\nm = arch_model(y)\nf = lambda m: m.forecast(reindex=False)\n",
        // Comprehension target shadows arch model
        "from arch import arch_model\nm = arch_model(y)\nxs = [m.forecast(reindex=False) for m in other]\n",
        // Closure resolves to enclosing function's non-arch binding, not module scope
        "from arch import arch_model\nm = arch_model(y)\ndef outer():\n    m = other()\n    def inner():\n        return m.forecast(reindex=False)\n",
        // Class body executes immediately before later module import
        "from other import arch_model\nclass C:\n    result = arch_model(y).forecast(reindex=False)\nfrom arch import arch_model\n",
        // `global` reassignment invalidates arch provenance
        "from arch import arch_model\nm = arch_model(y).fit()\ndef change():\n    global m\n    m = Other()\nchange()\nm.forecast(reindex=False)\n",
        // `nonlocal` reassignment invalidates arch provenance
        "from arch import arch_model\ndef outer():\n    m = arch_model(y).fit()\n    def change():\n        nonlocal m\n        m = Other()\n    change()\n    return m.forecast(reindex=False)\n",
        // Conditional competing import must not authorize safe fix
        "from other import arch_model\nif False:\n    from arch import arch_model\narch_model(y).forecast(reindex=False)\n",
        // Loop-carried local read before local assignment shadows outer module binding
        "from arch import arch_model\nm = arch_model(y)\ndef f(items):\n    for i, item in enumerate(items):\n        if i > 0:\n            m.forecast(horizon=3, reindex=False)\n        m = other(item)\n",
        // Loop-carried local read inside a comprehension shadows outer module binding
        "from arch import arch_model\nres = arch_model(y).fit()\ndef f(z):\n    for i in z:\n        if i:\n            _ = [res.forecast(reindex=False) for _ in z]\n        res = other()\n",
        // Recursive RHS resolution evaluates in the assignment's owning scope, not caller's scope
        "from arch import arch_model\nmodel = Other()\nresult = model.fit()\ndef run():\n    model = arch_model(y)\n    return result.forecast(reindex=False)\n",
        // Recursive RHS lookup in a class body also respects sequential execution order
        "from arch import arch_model\nm = Other()\nclass C:\n    alias = m\n    alias.forecast(reindex=False)\n    m = arch_model(y)\n",
        // Class body executes sequentially; reference before later class attribute resolves to outer binding
        "from arch import arch_model\nm = Other()\nclass C:\n    xs = [x for x in m.forecast(reindex=False)]\n    m = arch_model(y)\n",
        // Comprehension inside a class body skips enclosing class attributes in Python
        "from arch import arch_model\nm = Other()\nclass C:\n    m = arch_model([1, 2, 3])\n    xs = [m.forecast(reindex=False) for _ in range(1)]\n",
        // Star import can overwrite earlier imported alias
        "from arch import arch_model as cast\nfrom typing import *\nvalue = cast(object, Other()).forecast(reindex=False)\n",
        // Deferred lambda comprehension does not panic when building/resolving bindings
        "from arch import arch_model\nf = lambda xs: [x.forecast(reindex=False) for x in xs]\n",
        // Lambda parameter shadows pandas alias
        "import pandas as pd\ndef f(df):\n    return df['a'].apply(lambda pd: pd.Series(pd))\n",
        // Comprehension target shadows pandas alias
        "import pandas as pd\ndef f(df, xs):\n    return [df['a'].apply(pd.Series) for pd in xs]\n",
    ];

    let rule_set = baseline_rule_set();
    for (idx, src) in cases.iter().enumerate() {
        let result = xpx::check_source(src, Path::new("case.py"), &rule_set);
        assert!(result.syntax_error.is_none(), "case {idx} syntax error");
        assert!(
            result.diagnostics.is_empty(),
            "case {idx} should have 0 diagnostics, got: {:?}",
            result.diagnostics
        );
    }
}

#[test]
fn deferred_function_bodies_resolve_later_module_imports() {
    let source = "\
def run(df):
    return df[\"pair\"].apply(pd.Series)

import pandas as pd
";
    let result = xpx::check_source(source, Path::new("late_import.py"), &baseline_rule_set());
    assert_eq!(result.diagnostics.len(), 1);
    assert_eq!(result.diagnostics[0].rule.id, "pandas/apply-pd-series");
}

#[test]
fn pandas_apply_pd_series_preserves_alias_and_guards_unsafe_fixes() {
    let rule_set = baseline_rule_set();
    let aliased = "import pandas as p\ndef f(df):\n    return df[\"pair\"].apply(p.Series)\n";
    let res = xpx::check_source(aliased, Path::new("aliased.py"), &rule_set);
    assert_eq!(res.diagnostics.len(), 1);
    let (fixed, count) = apply_fixes(aliased, &res.diagnostics, true);
    assert_eq!(count, 1);
    assert!(fixed.contains("p.DataFrame("));

    let direct = "from pandas import Series\ndef f(df):\n    return df[\"pair\"].apply(Series)\n";
    let res2 = xpx::check_source(direct, Path::new("direct.py"), &rule_set);
    assert_eq!(res2.diagnostics.len(), 1);
    assert!(res2.diagnostics[0].fix.is_none());

    let side_effect =
        "import pandas as pd\ndef f(frames):\n    return next(frames)[\"pair\"].apply(pd.Series)\n";
    let res3 = xpx::check_source(side_effect, Path::new("se.py"), &rule_set);
    assert_eq!(res3.diagnostics.len(), 1);
    assert!(
        res3.diagnostics[0].fix.is_none(),
        "side-effecting receiver must not be duplicated by autofix"
    );
}

#[test]
fn cli_json_output_exit_codes_and_error_resilience() {
    let bin = env!("CARGO_BIN_EXE_xpx");
    let tmp = std::env::temp_dir().join(format!("xpx-cli-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).expect("create temp dir");

    let clean = tmp.join("clean.py");
    fs::write(&clean, "x = 1\n").expect("write clean");

    // Clean JSON output must be valid `[]` with exit code 0.
    let out = Command::new(bin)
        .args(["check", "--format", "json"])
        .arg(&clean)
        .output()
        .expect("run xpx");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "[]");

    // Unknown --select must fail with operational exit code 2.
    let bad_sel = Command::new(bin)
        .args(["check", "--select", "does-not-exist"])
        .arg(&clean)
        .output()
        .expect("run xpx");
    assert_eq!(bad_sel.status.code(), Some(2));

    // Missing path alongside valid file still emits valid JSON and checks readable siblings.
    let missing = tmp.join("does-not-exist.py");
    let partial = Command::new(bin)
        .args(["check", "--format", "json"])
        .arg(&missing)
        .arg(&clean)
        .output()
        .expect("run xpx");
    assert_eq!(partial.status.code(), Some(2));
    let parsed_partial: serde_json::Value =
        serde_json::from_slice(&partial.stdout).expect("valid json output");
    assert_eq!(parsed_partial[0]["kind"], "io-error");

    // Non-UTF-8 file must not abort checking valid sibling files; returns exit code 2.
    let bad_utf8 = tmp.join("latin1.py");
    fs::write(&bad_utf8, [0xff, 0xfe, b'\n']).expect("write invalid utf8");
    let mixed = Command::new(bin)
        .args(["check", "--format", "json"])
        .arg(&tmp)
        .output()
        .expect("run xpx");
    assert_eq!(mixed.status.code(), Some(2));
    let parsed: serde_json::Value =
        serde_json::from_slice(&mixed.stdout).expect("valid json output");
    assert_eq!(parsed.as_array().map(Vec::len), Some(1));
    assert_eq!(parsed[0]["kind"], "io-error");

    let _ = fs::remove_dir_all(&tmp);
}
